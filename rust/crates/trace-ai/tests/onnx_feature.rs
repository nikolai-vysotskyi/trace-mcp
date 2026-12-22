// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Feature-gated ONNX/sidecar tests. Compiled only with `--features onnx`.

#![cfg(feature = "onnx")]

use std::cell::{Cell, RefCell};

use serde_json::json;
use trace_ai::onnx::{
    apply_e5_prefix, is_e5_model, resolve_onnx_arena_mode, resolve_onnx_dtype,
    resolve_onnx_session_options, split_pipe_output, ExtractOptions, OnnxArenaMode, OnnxDtype,
    OnnxEmbeddingService, OnnxPipeline, OnnxProvider, OnnxProviderConfig, PipelineOutput,
    SidecarConfig, SidecarPipeline, TensorOutput, DEFAULT_DIMENSIONS, DEFAULT_MODEL,
};
use trace_ai::{AiError, AiResult, EmbeddingService, EmbeddingTask};

#[derive(Debug, Clone, Copy)]
enum Mode {
    FlatRows,
    RowsOutput,
    BatchErrorFallback,
}

struct MockPipeline {
    mode: Mode,
    calls: Cell<usize>,
    seen: RefCell<Vec<Vec<String>>>,
}

impl MockPipeline {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            calls: Cell::new(0),
            seen: RefCell::new(Vec::new()),
        }
    }
}

impl OnnxPipeline for MockPipeline {
    fn extract(&self, inputs: &[String], options: &ExtractOptions) -> AiResult<PipelineOutput> {
        assert_eq!(options.pooling, "mean");
        assert!(options.normalize);
        self.calls.set(self.calls.get() + 1);
        self.seen.borrow_mut().push(inputs.to_vec());
        match self.mode {
            Mode::FlatRows => {
                let mut data = Vec::with_capacity(inputs.len() * 3);
                for text in inputs {
                    data.push(text.len() as f32);
                    data.push(7.0);
                    data.push(9.0);
                }
                Ok(PipelineOutput::Flat(TensorOutput {
                    data,
                    dims: Some(vec![inputs.len(), 3]),
                }))
            }
            Mode::RowsOutput => Ok(PipelineOutput::Rows(
                inputs
                    .iter()
                    .map(|text| TensorOutput {
                        data: vec![text.len() as f32],
                        dims: Some(vec![1, 1]),
                    })
                    .collect(),
            )),
            Mode::BatchErrorFallback => {
                if inputs.len() > 1 {
                    Err(AiError::backend("backend rejects batches"))
                } else {
                    Ok(PipelineOutput::Flat(TensorOutput {
                        data: vec![inputs[0].len() as f32, 5.0],
                        dims: Some(vec![1, 2]),
                    }))
                }
            }
        }
    }
}

#[test]
fn e5_prefix_contract() {
    assert!(is_e5_model("Xenova/multilingual-e5-small"));
    assert!(is_e5_model("intfloat/multilingual-e5-small"));
    assert!(!is_e5_model("Xenova/all-MiniLM-L6-v2"));
    assert_eq!(
        apply_e5_prefix(
            "Xenova/multilingual-e5-small",
            "hello",
            EmbeddingTask::Query
        ),
        "query: hello"
    );
    assert_eq!(
        apply_e5_prefix(
            "Xenova/multilingual-e5-small",
            "hello",
            EmbeddingTask::Document
        ),
        "passage: hello"
    );
    assert_eq!(
        apply_e5_prefix("Xenova/all-MiniLM-L6-v2", "hello", EmbeddingTask::Query),
        "hello"
    );
}

#[test]
fn dtype_arena_and_session_options() {
    for name in ["fp32", "fp16", "q8", "int8", "uint8", "q4", "q4f16", "bnb4"] {
        let dtype = OnnxDtype::parse(name).unwrap_or_else(|| panic!("dtype {name}"));
        assert_eq!(dtype.as_str(), name);
    }
    assert_eq!(OnnxDtype::parse("unknown"), None);
    assert_eq!(resolve_onnx_dtype(Some("fp32")), OnnxDtype::Fp32);
    assert_eq!(resolve_onnx_dtype(Some("nope")), OnnxDtype::Q8);
    assert_eq!(
        resolve_onnx_arena_mode(Some("default")),
        OnnxArenaMode::Default
    );
    assert_eq!(resolve_onnx_arena_mode(Some("tuned")), OnnxArenaMode::Tuned);
    assert_eq!(
        resolve_onnx_session_options(Some("tuned")),
        Some(json!({ "enableMemPattern": false }))
    );
    assert_eq!(resolve_onnx_session_options(Some("default")), None);
}

#[test]
fn split_pipe_output_handles_tensor_rows_and_bare_single() {
    let flat = PipelineOutput::Flat(TensorOutput {
        data: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        dims: Some(vec![2, 3]),
    });
    assert_eq!(
        split_pipe_output(&flat, 2),
        Some(vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]])
    );

    let rows = PipelineOutput::Rows(vec![
        TensorOutput {
            data: vec![1.0],
            dims: None,
        },
        TensorOutput {
            data: vec![2.0],
            dims: None,
        },
    ]);
    assert_eq!(
        split_pipe_output(&rows, 2),
        Some(vec![vec![1.0], vec![2.0]])
    );
    assert_eq!(split_pipe_output(&rows, 1), None);

    let bare = PipelineOutput::Flat(TensorOutput {
        data: vec![1.0, 2.0],
        dims: None,
    });
    assert_eq!(split_pipe_output(&bare, 1), Some(vec![vec![1.0, 2.0]]));
    assert_eq!(split_pipe_output(&bare, 2), None);

    let wrong_len = PipelineOutput::Flat(TensorOutput {
        data: vec![1.0, 2.0],
        dims: Some(vec![2, 2]),
    });
    assert_eq!(split_pipe_output(&wrong_len, 2), None);
}

#[test]
fn split_pipe_output_rejects_overflowing_dims() {
    // Product count * width overflows usize (2 * usize::MAX): must return
    // None rather than panic in debug or wrap to 0 and slice OOB in release.
    let overflow = PipelineOutput::Flat(TensorOutput {
        data: Vec::new(),
        dims: Some(vec![2, usize::MAX]),
    });
    assert_eq!(split_pipe_output(&overflow, 2), None);

    let overflow_two = PipelineOutput::Flat(TensorOutput {
        data: Vec::new(),
        dims: Some(vec![3, usize::MAX / 2]),
    });
    assert_eq!(split_pipe_output(&overflow_two, 3), None);
}

#[test]
fn embedding_service_batches_once_truncates_and_prefixes() {
    let pipeline = MockPipeline::new(Mode::FlatRows);
    let service = OnnxEmbeddingService::new("Xenova/all-MiniLM-L6-v2", 2, OnnxDtype::Q8, &pipeline);
    assert_eq!(service.dimensions(), 2);
    assert_eq!(service.model_name(), "Xenova/all-MiniLM-L6-v2");
    assert_eq!(service.provider_name().as_deref(), Some("onnx"));
    assert_eq!(service.dtype(), OnnxDtype::Q8);

    let out = service
        .embed_batch(
            &["a".to_string(), "bb".to_string(), "ccc".to_string()],
            EmbeddingTask::Document,
        )
        .unwrap();
    assert_eq!(out, vec![vec![1.0, 7.0], vec![2.0, 7.0], vec![3.0, 7.0]]);
    assert_eq!(pipeline.calls.get(), 1);
    assert_eq!(
        pipeline.seen.borrow()[0],
        vec!["a".to_string(), "bb".to_string(), "ccc".to_string()]
    );

    let single = service.embed("hello", EmbeddingTask::Query).unwrap();
    assert_eq!(single, vec![5.0, 7.0]);
    assert_eq!(pipeline.calls.get(), 2);
}

#[test]
fn embedding_service_applies_e5_prefixes_before_the_pipeline() {
    let pipeline = MockPipeline::new(Mode::RowsOutput);
    let service =
        OnnxEmbeddingService::new("Xenova/multilingual-e5-small", 1, OnnxDtype::Q8, &pipeline);

    let query_rows = service
        .embed_batch(&["hello".to_string()], EmbeddingTask::Query)
        .unwrap();
    assert_eq!(query_rows, vec![vec![12.0]]); // len("query: hello") = 12
    let document_rows = service
        .embed_batch(&["hello".to_string()], EmbeddingTask::Document)
        .unwrap();
    assert_eq!(document_rows, vec![vec![14.0]]); // len("passage: hello") = 14
    let seen = pipeline.seen.borrow();
    assert_eq!(seen[0], vec!["query: hello".to_string()]);
    assert_eq!(seen[1], vec!["passage: hello".to_string()]);
}

#[test]
fn embedding_service_falls_back_to_per_text_calls_on_batch_error() {
    let pipeline = MockPipeline::new(Mode::BatchErrorFallback);
    let service = OnnxEmbeddingService::new("model", 2, OnnxDtype::Q8, &pipeline);

    let out = service
        .embed_batch(
            &["a".to_string(), "bb".to_string()],
            EmbeddingTask::Document,
        )
        .unwrap();
    assert_eq!(out, vec![vec![1.0, 5.0], vec![2.0, 5.0]]);
    assert_eq!(pipeline.calls.get(), 3); // one batched attempt + two per-text
    let seen = pipeline.seen.borrow();
    assert_eq!(seen[0], vec!["a".to_string(), "bb".to_string()]);
    assert_eq!(seen[1], vec!["a".to_string()]);
    assert_eq!(seen[2], vec!["bb".to_string()]);
}

#[test]
fn empty_batch_does_not_call_the_pipeline() {
    let pipeline = MockPipeline::new(Mode::FlatRows);
    let service = OnnxEmbeddingService::new("model", 3, OnnxDtype::Q8, &pipeline);
    assert!(service
        .embed_batch(&[], EmbeddingTask::Document)
        .unwrap()
        .is_empty());
    assert_eq!(pipeline.calls.get(), 0);
}

#[test]
fn provider_defaults_and_config_follow_ts() {
    let provider = OnnxProvider::new(None);
    assert_eq!(provider.model, DEFAULT_MODEL);
    assert_eq!(provider.dimensions, DEFAULT_DIMENSIONS);
    assert_eq!(provider.dtype, OnnxDtype::Q8);
    assert_eq!(provider.arena, OnnxArenaMode::Tuned);
    assert_eq!(
        provider.session_options(),
        Some(json!({ "enableMemPattern": false }))
    );

    let custom = OnnxProvider::new(Some(OnnxProviderConfig {
        model: Some("custom/model".to_string()),
        dimensions: Some(42),
        dtype: Some("fp32".to_string()),
        arena: Some("default".to_string()),
    }));
    assert_eq!(custom.model, "custom/model");
    assert_eq!(custom.dimensions, 42);
    assert_eq!(custom.dtype, OnnxDtype::Fp32);
    assert_eq!(custom.arena, OnnxArenaMode::Default);
    assert_eq!(custom.session_options(), None);

    let pipeline = MockPipeline::new(Mode::RowsOutput);
    let service = custom.embedding_service(&pipeline);
    assert_eq!(service.dimensions(), 42);
    assert_eq!(service.model_name(), "custom/model");
}

#[cfg(unix)]
#[test]
fn sidecar_pipeline_round_trips_json_and_reports_failures() {
    let rows_responder = "/bin/sh";
    let args = [
        "-c",
        "cat >/dev/null; printf '%s' '{\"rows\":[[1.0,2.0],[3.0,4.0]]}'",
    ];
    let config = SidecarConfig::new(rows_responder)
        .with_args(args)
        .with_model("sidecar-model")
        .with_dimensions(2);
    let sidecar = SidecarPipeline::new(config);
    assert_eq!(sidecar.config().model, "sidecar-model");

    let service = OnnxEmbeddingService::new("sidecar-model", 2, OnnxDtype::Q8, &sidecar);
    let out = service
        .embed_batch(&["a".to_string(), "b".to_string()], EmbeddingTask::Document)
        .unwrap();
    assert_eq!(out, vec![vec![1.0, 2.0], vec![3.0, 4.0]]);

    let failing = SidecarPipeline::new(
        SidecarConfig::new("/bin/sh").with_args(["-c", "cat >/dev/null; exit 3"]),
    );
    let err = failing
        .extract(&["a".to_string()], &ExtractOptions::mean_normalized())
        .unwrap_err();
    assert!(err.to_string().contains("sidecar exited"));

    // A sidecar that exits before consuming a request larger than the pipe
    // buffer triggers a stdin write error; the child must be killed/reaped
    // before the error is propagated, not dropped as a zombie/orphan.
    let closes_stdin_early =
        SidecarPipeline::new(SidecarConfig::new("/bin/sh").with_args(["-c", "exit 0"]));
    let huge = "x".repeat(1_000_000);
    let err = closes_stdin_early
        .extract(&[huge], &ExtractOptions::mean_normalized())
        .unwrap_err();
    assert!(
        err.to_string().contains("write sidecar request"),
        "expected stdin write error, got: {err}"
    );
}

#[test]
fn onnx_contract_snapshot() {
    let dtype_names: Vec<&str> = [
        OnnxDtype::Fp32,
        OnnxDtype::Fp16,
        OnnxDtype::Q8,
        OnnxDtype::Int8,
        OnnxDtype::Uint8,
        OnnxDtype::Q4,
        OnnxDtype::Q4f16,
        OnnxDtype::Bnb4,
    ]
    .into_iter()
    .map(|dtype| dtype.as_str())
    .collect();

    let e5_cases = [
        (
            "Xenova/multilingual-e5-small",
            "hello",
            EmbeddingTask::Query,
        ),
        (
            "Xenova/multilingual-e5-small",
            "hello",
            EmbeddingTask::Document,
        ),
        ("Xenova/all-MiniLM-L6-v2", "hello", EmbeddingTask::Query),
    ]
    .into_iter()
    .map(|(model, text, task)| {
        json!({
            "model": model,
            "text": text,
            "task": task.as_str(),
            "e5": is_e5_model(model),
            "prefixed": apply_e5_prefix(model, text, task),
        })
    })
    .collect::<Vec<_>>();

    let split_flat = split_pipe_output(
        &PipelineOutput::Flat(TensorOutput {
            data: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            dims: Some(vec![2, 3]),
        }),
        2,
    );
    let split_rows = split_pipe_output(
        &PipelineOutput::Rows(vec![
            TensorOutput {
                data: vec![1.0],
                dims: None,
            },
            TensorOutput {
                data: vec![2.0],
                dims: None,
            },
        ]),
        2,
    );

    let contract = json!({
        "default_model": DEFAULT_MODEL,
        "default_dimensions": DEFAULT_DIMENSIONS,
        "dtype_names": dtype_names,
        "e5_cases": e5_cases,
        "session_options": {
            "tuned": resolve_onnx_session_options(Some("tuned")),
            "default": resolve_onnx_session_options(Some("default")),
        },
        "split_outputs": {
            "flat_2x3": split_flat,
            "rows": split_rows,
        },
    });

    trace_testkit::assert_contract_matches("ai-onnx.json", &contract);
}
