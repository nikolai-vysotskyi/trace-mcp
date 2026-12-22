// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Lazy background embedding pipeline mirroring `src/ai/embedding-pipeline.ts`.
//!
//! Finds symbols without embeddings and embeds them in batches, with:
//! - provider/model/dimension consistency enforcement (drop + re-embed or
//!   throw `ProviderMismatchError` in strict mode);
//! - the persisted circuit breaker (`server_state.embedding_breaker`) with a
//!   10-minute cooldown and `FAILURE_THRESHOLD = 2` consecutive failed batches;
//! - stale-symbol protection: vectors are only stored when the symbol still
//!   exists and still produces the exact text that was embedded (deleted ids
//!   and reused ids are skipped; FK violations are treated as stale);
//! - batch size `DEFAULT_BATCH_SIZE = 50`.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{AiError, AiResult};
use crate::interfaces::{EmbeddingService, EmbeddingTask};
use crate::vector_store::BlobVectorStore;

/// Symbols per embedding batch (matches TS `DEFAULT_BATCH_SIZE`).
pub const DEFAULT_BATCH_SIZE: usize = 50;

/// Consecutive failed batches that trip the circuit breaker.
pub const FAILURE_THRESHOLD: u32 = 2;

/// Cooldown after the breaker trips (10 minutes).
pub const COOLDOWN_MS: i64 = 10 * 60 * 1000;

/// `server_state` key holding the persisted breaker JSON.
pub const BREAKER_STATE_KEY: &str = "embedding_breaker";

/// Injectable wall clock (epoch milliseconds) for deterministic tests.
pub trait Clock: Send + Sync {
    /// Current time in epoch milliseconds.
    fn now_ms(&self) -> i64;
}

/// System wall clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// Persisted circuit-breaker state stored in `server_state` (JSON keys match
/// the TS `EmbeddingBreakerState` serialization).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingBreakerState {
    /// Epoch ms until which embedding work is skipped (required; invalid rows
    /// are ignored like TS `typeof disabledUntilMs !== 'number'`).
    pub disabled_until_ms: i64,
    /// Consecutive failed batches at the time of writing.
    #[serde(default)]
    pub consecutive_failures: u32,
    /// Epoch ms of the most recent batch failure.
    #[serde(default)]
    pub last_failure_at: i64,
    /// Message from the most recent batch failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Failure diagnostics for one pipeline run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmbeddingRunDiagnostics {
    /// Count of batches that threw during this run.
    pub failed_batches: usize,
    /// True when the circuit breaker tripped (>= FAILURE_THRESHOLD failures).
    pub breaker_tripped: bool,
    /// Message from the most recent batch failure, if any.
    pub last_error: Option<String>,
    /// True when every failure so far in this run was a dimension mismatch.
    pub dimension_mismatch: bool,
}

/// Construction-time knobs for [`EmbeddingPipeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddingPipelineOptions {
    /// When true (default), provider/model/dim drift drops the vector store and
    /// re-embeds under the new config. When false, drift returns
    /// [`AiError::ProviderMismatch`].
    pub auto_rebuild_on_provider_mismatch: bool,
}

impl Default for EmbeddingPipelineOptions {
    fn default() -> Self {
        Self {
            auto_rebuild_on_provider_mismatch: true,
        }
    }
}

/// Symbol projection used to build embedding text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolEmbeddingInput {
    /// Symbol name.
    pub name: String,
    /// Fully qualified name (falls back to `name` when absent).
    pub fqn: Option<String>,
    /// Symbol kind (e.g. `class`, `function`, `method`).
    pub kind: String,
    /// Signature, included when non-empty.
    pub signature: Option<String>,
    /// Summary, included when non-empty.
    pub summary: Option<String>,
}

/// Build the embedding text exactly like TS `buildEmbeddingText`:
/// `kind`, `fqn ?? name`, then non-empty `signature` and `summary`, joined by
/// single spaces.
pub fn build_embedding_text(symbol: &SymbolEmbeddingInput) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    parts.push(symbol.kind.as_str());
    parts.push(symbol.fqn.as_deref().unwrap_or(symbol.name.as_str()));
    if let Some(signature) = symbol.signature.as_deref() {
        if !signature.is_empty() {
            parts.push(signature);
        }
    }
    if let Some(summary) = symbol.summary.as_deref() {
        if !summary.is_empty() {
            parts.push(summary);
        }
    }
    parts.join(" ")
}

/// Read the persisted breaker state, or `None` when absent/unparseable.
pub fn read_embedding_breaker_state(conn: &Connection) -> Option<EmbeddingBreakerState> {
    let raw = conn
        .query_row(
            "SELECT value FROM server_state WHERE key = ?1",
            [BREAKER_STATE_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()?;
    serde_json::from_str::<EmbeddingBreakerState>(&raw).ok()
}

/// Number of symbols without an embedding row.
pub fn count_unembedded_symbols(conn: &Connection) -> AiResult<usize> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM symbols s \
             LEFT JOIN symbol_embeddings se ON se.symbol_id = s.id \
             WHERE se.symbol_id IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(AiError::from_sqlite)?;
    Ok(count.max(0) as usize)
}

fn load_unembedded_symbols(
    conn: &Connection,
    limit: usize,
) -> AiResult<Vec<(i64, SymbolEmbeddingInput)>> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.name, s.fqn, s.kind, s.signature, s.summary \
             FROM symbols s \
             LEFT JOIN symbol_embeddings se ON se.symbol_id = s.id \
             WHERE se.symbol_id IS NULL \
             LIMIT ?1",
        )
        .map_err(AiError::from_sqlite)?;
    let rows = stmt
        .query_map([limit as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                SymbolEmbeddingInput {
                    name: row.get(1)?,
                    fqn: row.get(2)?,
                    kind: row.get(3)?,
                    signature: row.get(4)?,
                    summary: row.get(5)?,
                },
            ))
        })
        .map_err(AiError::from_sqlite)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(AiError::from_sqlite)?);
    }
    Ok(out)
}

fn query_symbol_input(conn: &Connection, id: i64) -> AiResult<Option<SymbolEmbeddingInput>> {
    conn.query_row(
        "SELECT name, fqn, kind, signature, summary FROM symbols WHERE id = ?1",
        [id],
        |row| {
            Ok(SymbolEmbeddingInput {
                name: row.get(0)?,
                fqn: row.get(1)?,
                kind: row.get(2)?,
                signature: row.get(3)?,
                summary: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(AiError::from_sqlite)
}

/// Lazy embedding pipeline over an index connection and vector store.
pub struct EmbeddingPipeline<'a> {
    conn: &'a Connection,
    embedding_service: &'a dyn EmbeddingService,
    vector_store: &'a BlobVectorStore<'a>,
    clock: Box<dyn Clock>,
    auto_rebuild: bool,
    consistent: bool,
    in_flight: bool,
    consecutive_failures: u32,
    disabled_until_ms: i64,
    breaker_notified: bool,
    diagnostics: EmbeddingRunDiagnostics,
    saw_non_mismatch_failure: bool,
    succeeded_this_process: bool,
}

impl<'a> EmbeddingPipeline<'a> {
    /// Construct with default options and the system clock, resuming any
    /// persisted cooldown from `server_state.embedding_breaker`.
    pub fn new(
        conn: &'a Connection,
        embedding_service: &'a dyn EmbeddingService,
        vector_store: &'a BlobVectorStore<'a>,
    ) -> Self {
        Self::with_clock(
            conn,
            embedding_service,
            vector_store,
            EmbeddingPipelineOptions::default(),
            Box::new(SystemClock),
        )
    }

    /// Construct with explicit options and the system clock.
    pub fn with_options(
        conn: &'a Connection,
        embedding_service: &'a dyn EmbeddingService,
        vector_store: &'a BlobVectorStore<'a>,
        options: EmbeddingPipelineOptions,
    ) -> Self {
        Self::with_clock(
            conn,
            embedding_service,
            vector_store,
            options,
            Box::new(SystemClock),
        )
    }

    /// Construct with explicit options and an injectable clock.
    pub fn with_clock(
        conn: &'a Connection,
        embedding_service: &'a dyn EmbeddingService,
        vector_store: &'a BlobVectorStore<'a>,
        options: EmbeddingPipelineOptions,
        clock: Box<dyn Clock>,
    ) -> Self {
        let persisted = read_embedding_breaker_state(conn);
        let now = clock.now_ms();
        let mut consecutive_failures = 0u32;
        let mut disabled_until_ms = 0i64;
        let mut breaker_notified = false;
        if let Some(state) = persisted {
            if state.disabled_until_ms > now {
                disabled_until_ms = state.disabled_until_ms;
                consecutive_failures = state.consecutive_failures;
                // Already announced by the process that tripped it.
                breaker_notified = true;
            } else if now.saturating_sub(state.last_failure_at) < COOLDOWN_MS {
                // A single run stops at its first failed batch; carry the
                // counter across restarts so the breaker can still trip.
                consecutive_failures = state.consecutive_failures;
            }
        }

        Self {
            conn,
            embedding_service,
            vector_store,
            clock,
            auto_rebuild: options.auto_rebuild_on_provider_mismatch,
            consistent: false,
            in_flight: false,
            consecutive_failures,
            disabled_until_ms,
            breaker_notified,
            diagnostics: EmbeddingRunDiagnostics::default(),
            saw_non_mismatch_failure: false,
            succeeded_this_process: false,
        }
    }

    fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Forget any open cooldown so the next run calls the provider (explicit
    /// user-driven `embed_repo`).
    pub fn reset_circuit_breaker(&mut self) {
        self.consecutive_failures = 0;
        self.disabled_until_ms = 0;
        self.breaker_notified = false;
        self.clear_breaker_state();
    }

    /// Snapshot of why the last run embedded fewer symbols than expected.
    pub fn last_run_diagnostics(&self) -> EmbeddingRunDiagnostics {
        self.diagnostics.clone()
    }

    fn persist_breaker_state(&self) {
        let state = EmbeddingBreakerState {
            disabled_until_ms: self.disabled_until_ms,
            consecutive_failures: self.consecutive_failures,
            last_failure_at: self.now_ms(),
            last_error: self.diagnostics.last_error.clone(),
        };
        if let Ok(json) = serde_json::to_string(&state) {
            // Best-effort: pre-migration DB without server_state, or readonly.
            let _ = self.conn.execute(
                "INSERT OR REPLACE INTO server_state (key, value) VALUES (?1, ?2)",
                params![BREAKER_STATE_KEY, json],
            );
        }
    }

    fn clear_breaker_state(&self) {
        let _ = self.conn.execute(
            "DELETE FROM server_state WHERE key = ?1",
            params![BREAKER_STATE_KEY],
        );
    }

    /// Verify stored vectors match the current model + dimensionality. On
    /// mismatch, drop vectors and re-stamp meta (or throw in strict mode).
    fn ensure_consistent(&mut self) -> AiResult<()> {
        if self.consistent {
            return Ok(());
        }
        // Providers with variable dims (Ollama) probe the real output length
        // before we stamp the vector store. A positive probe result wins even
        // if the provider did not also update `dimensions()` behind `&self`.
        let probed = self.embedding_service.probe_dimensions()?;
        let dim = match probed {
            Some(dim) if dim > 0 => dim,
            _ => self.embedding_service.dimensions(),
        };
        let model = self.embedding_service.model_name();
        let provider = self
            .embedding_service
            .provider_name()
            .unwrap_or_else(|| "unknown".to_string());

        if dim == 0 {
            self.consistent = true;
            return Ok(());
        }

        let meta = self.vector_store.get_meta()?;
        match meta {
            None => {
                // First run / post-migration: stamp without reindexing.
                self.vector_store.set_meta(&model, dim, Some(&provider))?;
            }
            Some(meta) => {
                let provider_matches = match meta.provider.as_deref() {
                    Some(stored) => stored == provider,
                    None => true,
                };
                if meta.model != model || meta.dim != dim || !provider_matches {
                    if !self.auto_rebuild {
                        return Err(AiError::ProviderMismatch {
                            stored_provider: meta
                                .provider
                                .clone()
                                .unwrap_or_else(|| "unknown".to_string()),
                            stored_model: meta.model.clone(),
                            active_provider: provider.clone(),
                            active_model: model.clone(),
                        });
                    }
                    self.vector_store.clear()?;
                    self.vector_store.set_meta(&model, dim, Some(&provider))?;
                } else if meta.provider.is_none() {
                    // Legacy index missing the provider column: backfill.
                    self.vector_store.set_meta(&model, dim, Some(&provider))?;
                }
            }
        }
        self.consistent = true;
        Ok(())
    }

    /// Embed and store a single symbol's text.
    pub fn index_symbol(&mut self, symbol_id: i64, text: &str) -> AiResult<()> {
        self.ensure_consistent()?;
        let embedding = self
            .embedding_service
            .embed(text, EmbeddingTask::Document)?;
        if !embedding.is_empty() {
            self.vector_store.insert(symbol_id, &embedding)?;
        }
        Ok(())
    }

    /// Find unembedded symbols and embed them in batches of
    /// [`DEFAULT_BATCH_SIZE`], returning the number newly embedded.
    pub fn index_unembedded(&mut self) -> AiResult<usize> {
        self.index_unembedded_batch(DEFAULT_BATCH_SIZE)
    }

    /// Same as [`EmbeddingPipeline::index_unembedded`] with an explicit batch
    /// size.
    pub fn index_unembedded_batch(&mut self, batch_size: usize) -> AiResult<usize> {
        if self.in_flight {
            return Ok(0);
        }
        if self.disabled_until_ms > self.now_ms() {
            return Ok(0);
        }

        self.in_flight = true;
        // Reset per-run failure accounting; breaker counters persist across runs.
        self.diagnostics = EmbeddingRunDiagnostics::default();
        self.saw_non_mismatch_failure = false;
        let result = self.run_unembedded(batch_size);
        self.in_flight = false;
        result
    }

    fn run_unembedded(&mut self, batch_size: usize) -> AiResult<usize> {
        self.ensure_consistent()?;
        let total_to_embed = count_unembedded_symbols(self.conn)?;
        if total_to_embed == 0 {
            return Ok(0);
        }

        let mut total_indexed = 0usize;
        loop {
            let batch = self.embed_batch(batch_size)?;
            total_indexed += batch;
            // Stop the loop if the breaker tripped during this batch.
            if self.disabled_until_ms > self.now_ms() {
                break;
            }
            if batch == 0 {
                break;
            }
        }
        Ok(total_indexed)
    }

    /// Embed one batch of unembedded symbols, returning how many were stored.
    fn embed_batch(&mut self, batch_size: usize) -> AiResult<usize> {
        let unembedded = load_unembedded_symbols(self.conn, batch_size)?;
        if unembedded.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = unembedded
            .iter()
            .map(|(_, symbol)| build_embedding_text(symbol))
            .collect();

        let embeddings = match self
            .embedding_service
            .embed_batch(&texts, EmbeddingTask::Document)
        {
            Ok(embeddings) => embeddings,
            Err(err) => {
                self.record_failure(&err);
                return Ok(0);
            }
        };
        // The provider answered — reachable, regardless of vector count.
        self.succeeded_this_process = true;

        let mut indexed = 0usize;
        let mut batch_error: Option<AiError> = None;
        for i in 0..embeddings.len().min(unembedded.len()) {
            let embedding = &embeddings[i];
            if embedding.is_empty() {
                continue;
            }
            let symbol_id = unembedded[i].0;
            // A reindex can commit while the provider call is in flight: skip
            // symbols that vanished or now produce different text.
            let current = match query_symbol_input(self.conn, symbol_id) {
                Ok(Some(current)) => current,
                Ok(None) => continue,
                Err(err) => {
                    batch_error = Some(err);
                    break;
                }
            };
            if build_embedding_text(&current) != texts[i] {
                continue;
            }
            match self.vector_store.insert(symbol_id, embedding) {
                Ok(()) => indexed += 1,
                Err(err) if err.is_foreign_key_violation() => continue,
                Err(err) => {
                    batch_error = Some(err);
                    break;
                }
            }
        }
        if let Some(err) = batch_error {
            self.record_failure(&err);
            return Ok(indexed);
        }
        self.on_batch_success();
        Ok(indexed)
    }

    fn on_batch_success(&mut self) {
        if self.consecutive_failures > 0 || self.breaker_notified {
            self.consecutive_failures = 0;
            self.breaker_notified = false;
            self.disabled_until_ms = 0;
            self.clear_breaker_state();
        }
    }

    fn record_failure(&mut self, err: &AiError) {
        self.diagnostics.failed_batches += 1;
        self.diagnostics.last_error = Some(err.to_string());

        if err.is_host_unreachable() && !self.succeeded_this_process {
            // Provider never answered in this process (local server not
            // running): expected environment state; trip immediately.
            self.diagnostics.breaker_tripped = true;
            self.consecutive_failures = self
                .consecutive_failures
                .saturating_add(1)
                .max(FAILURE_THRESHOLD);
            self.disabled_until_ms = self.now_ms() + COOLDOWN_MS;
            self.breaker_notified = true;
        } else {
            if err.is_dimension_mismatch() {
                if !self.saw_non_mismatch_failure {
                    self.diagnostics.dimension_mismatch = true;
                }
            } else {
                self.saw_non_mismatch_failure = true;
                self.diagnostics.dimension_mismatch = false;
            }
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            if self.consecutive_failures >= FAILURE_THRESHOLD && !self.breaker_notified {
                self.diagnostics.breaker_tripped = true;
                self.disabled_until_ms = self.now_ms() + COOLDOWN_MS;
                self.breaker_notified = true;
            } else if self.breaker_notified {
                // Already tripped: extend the cooldown so a still-broken
                // service is not probed the moment the window ends.
                self.disabled_until_ms = self.now_ms() + COOLDOWN_MS;
            }
        }
        self.persist_breaker_state();
    }

    /// Re-embed all symbols: clears existing vectors, re-stamps meta with the
    /// current model/dimension/provider, resets the breaker and drains the
    /// backlog.
    pub fn reindex_all(&mut self) -> AiResult<usize> {
        self.vector_store.clear()?;
        let dim = self.embedding_service.dimensions();
        if dim > 0 {
            let model = self.embedding_service.model_name();
            let provider = self
                .embedding_service
                .provider_name()
                .unwrap_or_else(|| "unknown".to_string());
            self.vector_store.set_meta(&model, dim, Some(&provider))?;
        }
        self.consistent = true;
        self.reset_circuit_breaker();
        self.index_unembedded()
    }
}
