// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Optional ONNX-compatible embedding backend (Cargo feature `onnx`).
//!
//! The default build links **no** ONNX runtime and downloads no models. This
//! module provides two opt-in seams mirroring `src/ai/onnx.ts`:
//!
//! 1. [`OnnxPipeline`] / [`OnnxEmbeddingService`]: the same batching, E5
//!    prefixing, output-shape splitting, truncation and per-text fallback
//!    semantics as the TS transformers.js provider, with a pure-Rust trait
//!    that a future `ort` backend can implement.
//! 2. [`SidecarPipeline`]: a documented JSON-over-stdio adapter that shells out
//!    to an external embedding process. It performs one provider call per
//!    batch so the Rust side keeps the pipeline semantics.
//!
//! Neither seam is compiled unless `--features onnx` is enabled.

use std::io::Write;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::error::{AiError, AiResult};
use crate::interfaces::{EmbeddingService, EmbeddingTask};

/// Default ONNX embedding model (matches TS `DEFAULT_MODEL`).
pub const DEFAULT_MODEL: &str = "Xenova/all-MiniLM-L6-v2";

/// Default embedding dimensionality (matches TS `DEFAULT_DIMENSIONS`).
pub const DEFAULT_DIMENSIONS: usize = 384;

/// Quantization dtypes accepted by the ONNX/transformers.js backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnnxDtype {
    /// 32-bit float (rollback precision).
    Fp32,
    /// 16-bit float.
    Fp16,
    /// 8-bit quantized (default; matches TS `DEFAULT_DTYPE`).
    #[default]
    Q8,
    /// 8-bit integer.
    Int8,
    /// Unsigned 8-bit integer.
    Uint8,
    /// 4-bit quantized.
    Q4,
    /// 4-bit quantized with fp16 activations.
    Q4f16,
    /// bnb4 quantization.
    Bnb4,
}

impl OnnxDtype {
    /// Parse a dtype name from the TS known set.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fp32" => Some(Self::Fp32),
            "fp16" => Some(Self::Fp16),
            "q8" => Some(Self::Q8),
            "int8" => Some(Self::Int8),
            "uint8" => Some(Self::Uint8),
            "q4" => Some(Self::Q4),
            "q4f16" => Some(Self::Q4f16),
            "bnb4" => Some(Self::Bnb4),
            _ => None,
        }
    }

    /// Canonical dtype string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fp32 => "fp32",
            Self::Fp16 => "fp16",
            Self::Q8 => "q8",
            Self::Int8 => "int8",
            Self::Uint8 => "uint8",
            Self::Q4 => "q4",
            Self::Q4f16 => "q4f16",
            Self::Bnb4 => "bnb4",
        }
    }
}

/// ORT session-arena mode (TRA-1608): `tuned` disables the memory-pattern
/// planner (`enableMemPattern: false`); `default` leaves stock ORT options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnnxArenaMode {
    /// Disable the memory-pattern planner (default).
    #[default]
    Tuned,
    /// Stock ORT session options (rollback path).
    Default,
}

impl OnnxArenaMode {
    /// Parse an arena mode string from the TS known set.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "tuned" => Some(Self::Tuned),
            "default" => Some(Self::Default),
            _ => None,
        }
    }

    /// Canonical arena mode string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tuned => "tuned",
            Self::Default => "default",
        }
    }
}

/// Resolve the dtype: explicit known value wins, then `TRACE_MCP_ONNX_DTYPE`,
/// then `q8`; unknown values fall through (matching TS).
pub fn resolve_onnx_dtype(explicit: Option<&str>) -> OnnxDtype {
    if let Some(value) = explicit {
        if let Some(dtype) = OnnxDtype::parse(value) {
            return dtype;
        }
    }
    if let Ok(value) = std::env::var("TRACE_MCP_ONNX_DTYPE") {
        if let Some(dtype) = OnnxDtype::parse(&value) {
            return dtype;
        }
    }
    OnnxDtype::Q8
}

/// Resolve the ORT arena mode: explicit known value wins, then
/// `TRACE_MCP_ONNX_ARENA`, then `tuned`.
pub fn resolve_onnx_arena_mode(explicit: Option<&str>) -> OnnxArenaMode {
    if let Some(value) = explicit {
        if let Some(mode) = OnnxArenaMode::parse(value) {
            return mode;
        }
    }
    if let Ok(value) = std::env::var("TRACE_MCP_ONNX_ARENA") {
        if let Some(mode) = OnnxArenaMode::parse(&value) {
            return mode;
        }
    }
    OnnxArenaMode::Tuned
}

/// Session options for the ORT inference session behind the pipeline.
/// Returns `None` in `default` mode (stock ORT behaviour).
pub fn resolve_onnx_session_options(explicit: Option<&str>) -> Option<serde_json::Value> {
    match resolve_onnx_arena_mode(explicit) {
        OnnxArenaMode::Default => None,
        OnnxArenaMode::Tuned => Some(serde_json::json!({ "enableMemPattern": false })),
    }
}

/// True for E5-family models (require `query:` / `passage:` prefixes).
pub fn is_e5_model(model: &str) -> bool {
    model.to_ascii_lowercase().contains("e5")
}

/// Apply the E5 task prefix; non-E5 models return the text unchanged.
pub fn apply_e5_prefix(model: &str, text: &str, task: EmbeddingTask) -> String {
    if !is_e5_model(model) {
        return text.to_string();
    }
    match task {
        EmbeddingTask::Query => format!("query: {text}"),
        EmbeddingTask::Document => format!("passage: {text}"),
    }
}

/// Raw pipeline output shape: row-major flat `data` plus optional `dims`.
#[derive(Debug, Clone, PartialEq)]
pub struct TensorOutput {
    /// Flat row-major values.
    pub data: Vec<f32>,
    /// Optional tensor dimensions (`[N, D]`).
    pub dims: Option<Vec<usize>>,
}

/// Output of one pipeline extraction call. Mirrors transformers.js returning
/// either one tensor (`Flat`) or an array of per-text outputs (`Rows`).
#[derive(Debug, Clone, PartialEq)]
pub enum PipelineOutput {
    /// Single flat tensor (`{ data, dims }`).
    Flat(TensorOutput),
    /// Array of per-text outputs (legacy mocks/shims).
    Rows(Vec<TensorOutput>),
}

/// Options passed to the extraction pipeline.
#[derive(Debug, Clone, Serialize)]
pub struct ExtractOptions {
    /// Pooling strategy (`mean` / `cls` / `none`).
    pub pooling: &'static str,
    /// Normalize embeddings to unit length.
    pub normalize: bool,
}

impl ExtractOptions {
    /// Mean-pooling with L2 normalization (the TS call site).
    pub fn mean_normalized() -> Self {
        Self {
            pooling: "mean",
            normalize: true,
        }
    }
}

/// Split a pipeline result into one vector per input text. Handles the real
/// tensor shape (`dims: [N, D]`), an array of per-text outputs, and a bare
/// output for the single-text case. Returns `None` on unexpected shapes.
pub fn split_pipe_output(output: &PipelineOutput, count: usize) -> Option<Vec<Vec<f32>>> {
    match output {
        PipelineOutput::Rows(rows) => {
            if rows.len() != count {
                return None;
            }
            Some(rows.iter().map(|row| row.data.clone()).collect())
        }
        PipelineOutput::Flat(tensor) => {
            if let Some(dims) = &tensor.dims {
                if dims.len() == 2 && dims[0] == count {
                    let width = dims[1];
                    // A hostile/buggy backend can report a width whose product
                    // with `count` overflows; reject before indexing so debug
                    // builds don't panic and release builds don't wrap.
                    let total = count.checked_mul(width)?;
                    if tensor.data.len() != total {
                        return None;
                    }
                    let mut out = Vec::with_capacity(count);
                    for i in 0..count {
                        let start = i.checked_mul(width)?;
                        let end = start.checked_add(width)?;
                        let row = tensor.data.get(start..end)?;
                        out.push(row.to_vec());
                    }
                    return Some(out);
                }
            }
            if count == 1 {
                return Some(vec![tensor.data.clone()]);
            }
            None
        }
    }
}

/// Pure-Rust seam for an ONNX feature-extraction pipeline (e.g. an `ort`
/// implementation or [`SidecarPipeline`]).
pub trait OnnxPipeline {
    /// Run one batched extraction call. Implementations must perform a single
    /// model call for the whole `inputs` slice when they can.
    fn extract(&self, inputs: &[String], options: &ExtractOptions) -> AiResult<PipelineOutput>;
}

/// ONNX-compatible embedding service mirroring the TS `OnnxEmbeddingService`.
pub struct OnnxEmbeddingService<'a, P: OnnxPipeline + ?Sized> {
    model: String,
    dims: usize,
    dtype: OnnxDtype,
    pipeline: &'a P,
}

impl<'a, P: OnnxPipeline + ?Sized> OnnxEmbeddingService<'a, P> {
    /// Build the service for `model`/`dims`/`dtype` over `pipeline`.
    pub fn new(model: impl Into<String>, dims: usize, dtype: OnnxDtype, pipeline: &'a P) -> Self {
        Self {
            model: model.into(),
            dims,
            dtype,
            pipeline,
        }
    }

    /// Configured quantization dtype.
    pub fn dtype(&self) -> OnnxDtype {
        self.dtype
    }

    fn embed_batch_inner(&self, texts: &[String], task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let prefixed: Vec<String> = texts
            .iter()
            .map(|text| apply_e5_prefix(&self.model, text, task))
            .collect();
        let options = ExtractOptions::mean_normalized();

        // One model pass for the whole batch; fall back to per-text calls when
        // the backend rejects batches or returns an unexpected shape.
        if let Ok(output) = self.pipeline.extract(&prefixed, &options) {
            if let Some(rows) = split_pipe_output(&output, prefixed.len()) {
                return Ok(rows
                    .into_iter()
                    .map(|row| row.into_iter().take(self.dims).collect())
                    .collect());
            }
        }

        let mut results = Vec::with_capacity(prefixed.len());
        for text in &prefixed {
            let output = self
                .pipeline
                .extract(std::slice::from_ref(text), &options)?;
            let mut rows = split_pipe_output(&output, 1).unwrap_or_default();
            let row = rows.pop().unwrap_or_default();
            results.push(row.into_iter().take(self.dims).collect());
        }
        Ok(results)
    }
}

impl<P: OnnxPipeline + ?Sized> EmbeddingService for OnnxEmbeddingService<'_, P> {
    fn embed(&self, text: &str, task: EmbeddingTask) -> AiResult<Vec<f32>> {
        let texts = [text.to_string()];
        let mut batch = self.embed_batch_inner(&texts, task)?;
        Ok(batch.pop().unwrap_or_default())
    }

    fn embed_batch(&self, texts: &[String], task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        self.embed_batch_inner(texts, task)
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    fn model_name(&self) -> String {
        self.model.clone()
    }

    fn provider_name(&self) -> Option<String> {
        Some("onnx".to_string())
    }
}

/// Configuration for the ONNX provider facade.
#[derive(Debug, Clone, Default)]
pub struct OnnxProviderConfig {
    /// Model id; defaults to [`DEFAULT_MODEL`].
    pub model: Option<String>,
    /// Output dimensionality; defaults to [`DEFAULT_DIMENSIONS`].
    pub dimensions: Option<usize>,
    /// Dtype name resolved via [`resolve_onnx_dtype`].
    pub dtype: Option<String>,
    /// Arena mode name resolved via [`resolve_onnx_arena_mode`].
    pub arena: Option<String>,
}

/// Embedding-only ONNX provider facade matching `OnnxProvider`.
#[derive(Debug, Clone)]
pub struct OnnxProvider {
    /// Resolved model id.
    pub model: String,
    /// Resolved dimensions.
    pub dimensions: usize,
    /// Resolved dtype.
    pub dtype: OnnxDtype,
    /// Resolved arena mode.
    pub arena: OnnxArenaMode,
}

impl Default for OnnxProvider {
    fn default() -> Self {
        Self::new(None)
    }
}

impl OnnxProvider {
    /// Construct the provider from optional config (env knobs apply when
    /// fields are unset, mirroring the TS constructor).
    pub fn new(config: Option<OnnxProviderConfig>) -> Self {
        let config = config.unwrap_or_default();
        Self {
            model: config.model.unwrap_or_else(|| DEFAULT_MODEL.to_string()),
            dimensions: config.dimensions.unwrap_or(DEFAULT_DIMENSIONS),
            dtype: resolve_onnx_dtype(config.dtype.as_deref()),
            arena: resolve_onnx_arena_mode(config.arena.as_deref()),
        }
    }

    /// Build an embedding service over a supplied [`OnnxPipeline`].
    pub fn embedding_service<'a, P: OnnxPipeline + ?Sized>(
        &self,
        pipeline: &'a P,
    ) -> OnnxEmbeddingService<'a, P> {
        OnnxEmbeddingService::new(&self.model, self.dimensions, self.dtype, pipeline)
    }

    /// Session options implied by the resolved arena mode.
    pub fn session_options(&self) -> Option<serde_json::Value> {
        match self.arena {
            OnnxArenaMode::Default => None,
            OnnxArenaMode::Tuned => Some(serde_json::json!({ "enableMemPattern": false })),
        }
    }
}

/// Configuration for [`SidecarPipeline`].
#[derive(Debug, Clone)]
pub struct SidecarConfig {
    /// Executable to spawn.
    pub program: String,
    /// Arguments passed to the executable.
    pub args: Vec<String>,
    /// Model id reported to the sidecar.
    pub model: String,
    /// Dimensions the sidecar is expected to report.
    pub dimensions: usize,
    /// Dtype reported to the sidecar.
    pub dtype: OnnxDtype,
    /// Arena mode translated into `sessionOptions`.
    pub arena: OnnxArenaMode,
}

impl SidecarConfig {
    /// Create a default sidecar config for `program` (MiniLM model, 384 dims,
    /// `q8`, tuned arena).
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            model: DEFAULT_MODEL.to_string(),
            dimensions: DEFAULT_DIMENSIONS,
            dtype: OnnxDtype::Q8,
            arena: OnnxArenaMode::Tuned,
        }
    }

    /// Append CLI arguments.
    pub fn with_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    /// Override the model id.
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Override the expected vector dimensions.
    pub fn with_dimensions(mut self, dimensions: usize) -> Self {
        self.dimensions = dimensions;
        self
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SidecarRequest<'a> {
    model: &'a str,
    dtype: &'a str,
    session_options: Option<serde_json::Value>,
    inputs: &'a [String],
    options: &'a ExtractOptions,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SidecarResponse {
    Rows {
        rows: Vec<Vec<f32>>,
    },
    Flat {
        data: Vec<f32>,
        #[serde(default)]
        dims: Option<Vec<usize>>,
    },
}

/// JSON-over-stdio sidecar adapter implementing [`OnnxPipeline`].
///
/// Protocol (one invocation per `extract` call, UTF-8 JSON):
/// - request on stdin:
///   `{"model":"…","dtype":"q8","sessionOptions":null|{…},"inputs":[…],
///     "options":{"pooling":"mean","normalize":true}}`
/// - response on stdout: `{"rows":[[f32,…],…]}` or
///   `{"data":[f32,…],"dims":[n,d]}`.
///
/// A future native `ort` backend can replace this without touching the
/// embedding service.
pub struct SidecarPipeline {
    config: SidecarConfig,
}

impl SidecarPipeline {
    /// Wrap a sidecar config.
    pub fn new(config: SidecarConfig) -> Self {
        Self { config }
    }

    /// Borrow the configuration.
    pub fn config(&self) -> &SidecarConfig {
        &self.config
    }
}

impl OnnxPipeline for SidecarPipeline {
    fn extract(&self, inputs: &[String], options: &ExtractOptions) -> AiResult<PipelineOutput> {
        let session_options = match self.config.arena {
            OnnxArenaMode::Default => None,
            OnnxArenaMode::Tuned => Some(serde_json::json!({ "enableMemPattern": false })),
        };
        let request = SidecarRequest {
            model: &self.config.model,
            dtype: self.config.dtype.as_str(),
            session_options,
            inputs,
            options,
        };
        let payload = serde_json::to_vec(&request)
            .map_err(|e| AiError::Backend(format!("serialize sidecar request: {e}")))?;

        let mut child = Command::new(&self.config.program)
            .args(&self.config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| AiError::Backend(format!("spawn sidecar {}: {e}", self.config.program)))?;
        let write_result = match child.stdin.take() {
            Some(mut stdin) => {
                let result = stdin
                    .write_all(&payload)
                    .and_then(|_| stdin.write_all(b"\n"));
                // Close the pipe so a child that reads to EOF can finish.
                drop(stdin);
                result
            }
            None => Ok(()),
        };
        if let Err(err) = write_result {
            // Reap the spawned process before returning: dropping a `Child`
            // does not wait, and broken-pipe errors happen exactly when the
            // sidecar exited/closed stdin early. Kill first (best-effort) in
            // case it is still running, then wait to avoid a zombie.
            let _ = child.kill();
            let _ = child.wait();
            return Err(AiError::Backend(format!("write sidecar request: {err}")));
        }
        let output = child
            .wait_with_output()
            .map_err(|e| AiError::Backend(format!("wait sidecar: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AiError::Backend(format!(
                "sidecar exited with {}: {}",
                output.status,
                stderr.trim()
            )));
        }
        let response: SidecarResponse = serde_json::from_slice(&output.stdout)
            .map_err(|e| AiError::Backend(format!("parse sidecar response: {e}")))?;
        Ok(match response {
            SidecarResponse::Rows { rows } => PipelineOutput::Rows(
                rows.into_iter()
                    .map(|data| TensorOutput { data, dims: None })
                    .collect(),
            ),
            SidecarResponse::Flat { data, dims } => {
                PipelineOutput::Flat(TensorOutput { data, dims })
            }
        })
    }
}
