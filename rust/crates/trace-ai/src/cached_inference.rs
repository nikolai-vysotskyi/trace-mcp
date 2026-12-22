// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Wrapper adding the content-addressable inference cache to any
//! [`InferenceService`]. Mirrors `src/ai/cached-inference.ts`.

use crate::error::AiResult;
use crate::inference_cache::InferenceCache;
use crate::interfaces::{FinishReason, GenerateOptions, GenerateResult, InferenceService};

/// Wraps an inference service with [`InferenceCache`].
pub struct CachedInferenceService<'a> {
    inner: &'a dyn InferenceService,
    cache: &'a InferenceCache<'a>,
    model: String,
}

impl<'a> CachedInferenceService<'a> {
    /// Wrap `inner` for `model` using `cache`.
    pub fn new(
        inner: &'a dyn InferenceService,
        cache: &'a InferenceCache<'a>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            inner,
            cache,
            model: model.into(),
        }
    }

    /// Drop one cached prompt response.
    pub fn invalidate(&self, prompt: &str, max_tokens: Option<u32>) -> AiResult<()> {
        self.cache.delete(&self.model, prompt, max_tokens)
    }
}

impl InferenceService for CachedInferenceService<'_> {
    fn generate(&self, prompt: &str, options: &GenerateOptions) -> AiResult<String> {
        Ok(self.generate_detailed(prompt, options)?.text)
    }

    fn generate_detailed(
        &self,
        prompt: &str,
        options: &GenerateOptions,
    ) -> AiResult<GenerateResult> {
        if let Some(cached) = self.cache.get(&self.model, prompt, options.max_tokens)? {
            return Ok(GenerateResult {
                text: cached,
                finish_reason: Some(FinishReason::Stop),
                raw_finish_reason: None,
            });
        }

        let result = self.inner.generate_detailed(prompt, options)?;
        if !result.text.is_empty() {
            self.cache
                .set(&self.model, prompt, &result.text, options.max_tokens)?;
        }
        Ok(result)
    }

    fn is_fallback(&self) -> bool {
        self.inner.is_fallback()
    }
}
