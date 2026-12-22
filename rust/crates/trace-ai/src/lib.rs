// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Feature-gated AI/embeddings foundation for the trace-mcp Rust rewrite.
//!
//! Mirrors the storage and pipeline semantics of the TypeScript `src/ai/*`
//! layer while keeping the default Rust build free of ONNX and native
//! extensions:
//!
//! - [`BlobVectorStore`] is byte-compatible with schema v37
//!   (`symbol_embeddings` little-endian `f32` BLOBs, `embedding_meta`
//!   `model`/`dim`/`provider` text rows) and optionally accelerates search
//!   through the sqlite-vec `vec_symbol_embeddings` vec0 table.
//! - [`EmbeddingPipeline`] is the lazy batching pipeline with provider/model
//!   consistency enforcement, stale-symbol protection and the persisted
//!   `server_state.embedding_breaker` circuit breaker.
//! - [`InferenceCache`] / [`CachedInferenceService`] preserve the
//!   content-addressable `inference_cache` key and TTL semantics.
//!
//! # Cargo features
//!
//! All features are **off by default**:
//!
//! - `onnx`: compiles the [`onnx`] module (ONNX-compatible batching service,
//!   [`onnx::OnnxPipeline`] trait, and the JSON sidecar adapter). No ONNX
//!   runtime or model download is linked.
//! - `sqlite-vec`: lets [`vec_extension::Vec0Index`] load a sqlite-vec shared
//!   library from `TRACE_MCP_SQLITE_VEC_PATH` (enables rusqlite's
//!   `load_extension` feature).
//!
//! Consumers opt into this crate explicitly (for example
//! `trace-cli --features ai`); it is never part of the default binary.

pub mod cached_inference;
pub mod embedding_pipeline;
pub mod error;
pub mod fallback;
pub mod inference_cache;
pub mod interfaces;
pub mod vec_extension;
pub mod vector_store;

#[cfg(feature = "onnx")]
pub mod onnx;

pub use cached_inference::CachedInferenceService;
pub use embedding_pipeline::{
    build_embedding_text, count_unembedded_symbols, read_embedding_breaker_state, Clock,
    EmbeddingBreakerState, EmbeddingPipeline, EmbeddingPipelineOptions, EmbeddingRunDiagnostics,
    SymbolEmbeddingInput, SystemClock, BREAKER_STATE_KEY, COOLDOWN_MS, DEFAULT_BATCH_SIZE,
    FAILURE_THRESHOLD,
};
pub use error::{AiError, AiResult};
pub use fallback::{FallbackEmbeddingService, FallbackInferenceService};
pub use inference_cache::{cache_key, prompt_hash, InferenceCache};
pub use interfaces::{
    EmbeddingService, EmbeddingTask, FinishReason, GenerateOptions, GenerateResult,
    InferenceService,
};
pub use vec_extension::{is_safe_sqlite_identifier, Vec0Index, VEC_TABLE_NAME};
pub use vector_store::{
    decode_embedding, encode_embedding, should_rebuild_vec_index, BlobVectorStore, EmbeddingMeta,
    ProviderCheckResult, ProviderIdentity, VecReconcileResult, VectorHit, VEC_REBUILD_MIN_ORPHANS,
    VEC_REBUILD_ORPHAN_RATIO,
};

#[cfg(feature = "onnx")]
pub use onnx::{
    apply_e5_prefix, is_e5_model, resolve_onnx_arena_mode, resolve_onnx_dtype,
    resolve_onnx_session_options, ExtractOptions, OnnxArenaMode, OnnxDtype, OnnxEmbeddingService,
    OnnxPipeline, OnnxProvider, OnnxProviderConfig, PipelineOutput, SidecarConfig, SidecarPipeline,
    TensorOutput, DEFAULT_DIMENSIONS, DEFAULT_MODEL,
};
