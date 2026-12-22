// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! No-op fallbacks mirroring `src/ai/fallback.ts`.
//!
//! Used when AI is disabled, unavailable, or the active provider is
//! embedding-only. They never fail and never produce vectors/responses.

use crate::error::AiResult;
use crate::interfaces::{
    EmbeddingService, EmbeddingTask, FinishReason, GenerateOptions, GenerateResult,
    InferenceService,
};

/// Embedding service that returns no vectors (dimension `0`).
#[derive(Debug, Clone, Copy, Default)]
pub struct FallbackEmbeddingService;

impl EmbeddingService for FallbackEmbeddingService {
    fn embed(&self, _text: &str, _task: EmbeddingTask) -> AiResult<Vec<f32>> {
        Ok(Vec::new())
    }

    fn embed_batch(&self, _texts: &[String], _task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        // Matches TS: fallback embedBatch returns [] regardless of input count.
        Ok(Vec::new())
    }

    fn dimensions(&self) -> usize {
        0
    }

    fn model_name(&self) -> String {
        String::new()
    }

    fn provider_name(&self) -> Option<String> {
        Some("fallback".to_string())
    }
}

/// Inference service that returns an empty response with `unsupported`.
#[derive(Debug, Clone, Copy, Default)]
pub struct FallbackInferenceService;

impl InferenceService for FallbackInferenceService {
    fn generate(&self, _prompt: &str, _options: &GenerateOptions) -> AiResult<String> {
        Ok(String::new())
    }

    fn generate_detailed(
        &self,
        _prompt: &str,
        _options: &GenerateOptions,
    ) -> AiResult<GenerateResult> {
        Ok(GenerateResult {
            text: String::new(),
            finish_reason: Some(FinishReason::Unsupported),
            raw_finish_reason: None,
        })
    }

    fn is_fallback(&self) -> bool {
        true
    }
}
