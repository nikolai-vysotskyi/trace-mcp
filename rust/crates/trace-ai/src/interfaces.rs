// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Provider interfaces mirroring `src/ai/interfaces.ts`.
//!
//! The TypeScript implementation is `async` because providers do network I/O.
//! The Rust foundation keeps these traits synchronous and runtime-agnostic:
//! async callers can run them on a blocking pool, and `EmbeddingService` /
//! `InferenceService` remain object-safe for `&dyn` usage.

use crate::error::AiResult;

/// Hint for providers that embed indexing documents and search queries
/// differently (Voyage `input_type`, Vertex `task_type`, E5 prefixes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EmbeddingTask {
    /// Indexing path (default).
    #[default]
    Document,
    /// Query path — callers embedding a search query should pass this.
    Query,
}

impl EmbeddingTask {
    /// Canonical lower-case task name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Query => "query",
        }
    }
}

/// Optional embedding service. Everything degrades gracefully: the fallback
/// service returns empty vectors and dimension `0`.
pub trait EmbeddingService {
    /// Embed one text.
    fn embed(&self, text: &str, task: EmbeddingTask) -> AiResult<Vec<f32>>;
    /// Embed a batch of texts (one vector per input, in input order).
    fn embed_batch(&self, texts: &[String], task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>>;
    /// Configured output dimensionality (`0` for the no-op/fallback service).
    fn dimensions(&self) -> usize;
    /// Identifier of the embedding model in use (empty for no-op/fallback).
    fn model_name(&self) -> String;
    /// Identifier of the embedding provider (e.g. `openai`, `ollama`, `onnx`).
    /// Absent implementations default to `None` (stamped as `unknown`).
    fn provider_name(&self) -> Option<String> {
        None
    }
    /// Optional dimension probe for providers whose output size varies by
    /// model (Ollama). Returns the real dimension when known.
    fn probe_dimensions(&self) -> AiResult<Option<usize>> {
        Ok(None)
    }
}

/// Options for one inference call. Mirrors the `{ maxTokens, temperature }`
/// option bag in the TypeScript interfaces (abort signals are host-specific;
/// spawn/cancel around the blocking call instead).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GenerateOptions {
    /// Output-token budget (part of the cache key when set).
    pub max_tokens: Option<u32>,
    /// Sampling temperature.
    pub temperature: Option<f32>,
}

/// Reason an inference generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// Natural stop or end of turn.
    Stop,
    /// Hit the output-token limit.
    Length,
    /// Provider content filter.
    ContentFilter,
    /// Request failed.
    Error,
    /// Feature/backend unsupported (fallback provider).
    Unsupported,
    /// Anything else.
    Unknown,
}

impl FinishReason {
    /// Canonical camelCase label matching `src/ai/interfaces.ts`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Length => "length",
            Self::ContentFilter => "content_filter",
            Self::Error => "error",
            Self::Unsupported => "unsupported",
            Self::Unknown => "unknown",
        }
    }
}

/// Result of an inference call.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenerateResult {
    /// Generated text.
    pub text: String,
    /// Normalized finish reason, when the provider reports one.
    pub finish_reason: Option<FinishReason>,
    /// Raw provider finish reason.
    pub raw_finish_reason: Option<String>,
}

/// Optional inference (chat/summarization) service.
pub trait InferenceService {
    /// Generate text for `prompt`.
    fn generate(&self, prompt: &str, options: &GenerateOptions) -> AiResult<String>;
    /// Detailed generation; default wraps [`InferenceService::generate`].
    fn generate_detailed(
        &self,
        prompt: &str,
        options: &GenerateOptions,
    ) -> AiResult<GenerateResult> {
        Ok(GenerateResult {
            text: self.generate(prompt, options)?,
            finish_reason: None,
            raw_finish_reason: None,
        })
    }
    /// True for the no-op/fallback service.
    fn is_fallback(&self) -> bool {
        false
    }
}
