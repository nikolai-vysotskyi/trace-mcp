# trace-ai — feature-gated AI / embeddings foundation (WP-J)

Rust counterpart of the TypeScript `src/ai/*` foundation: schema-v37-compatible
embedding storage, optional sqlite-vec accelerator, lazy batching pipeline with
provider/model consistency + persisted circuit breaker, inference cache, and an
opt-in ONNX-compatible backend seam.

**Everything is OFF by default.** The default Rust workspace build links no
ONNX runtime, downloads no model, and never dynamically loads sqlite-vec.

Full notes (enablement, compatibility contracts, gaps):
[`docs/rust-ai.md`](../../../docs/rust-ai.md).

## Cargo features

| Feature | Default | Effect |
|---|---|---|
| *(none)* | on | Pure-Rust BLOB vector store, pipeline, inference cache, vec0 SQL compatibility helpers (active only if the connection already has `vec_version()`). |
| `onnx` | **off** | Compiles the `onnx` module: `OnnxPipeline` trait, `OnnxEmbeddingService` (batching/E5 prefix/shape splitting/per-text fallback), `OnnxProvider` config facade and the JSON-stdio `SidecarPipeline` adapter. Still links no native ONNX runtime. |
| `sqlite-vec` | **off** | Enables rusqlite's `load_extension` feature so `Vec0Index::try_create` may load a sqlite-vec shared library from `TRACE_MCP_SQLITE_VEC_PATH` (entry point `sqlite3_vec_init`). |

`trace-cli` exposes an opt-in consumer feature:
`trace-cli --features ai` enables the optional `trace-ai` dependency (no CLI
command uses it yet; wired for the upcoming `embed_repo`/AI integration).

## Quick checks

```bash
cd rust
cargo test -p trace-ai                      # default build, no ONNX/sqlite-vec
cargo test -p trace-ai --features onnx      # ONNX seam + sidecar adapter
cargo test -p trace-ai --features sqlite-vec # extension loading path compiles
cargo build -p trace-cli --features ai      # consumer opt-in
```

Fixtures: `rust/fixtures/wp-j/embedding-fixture.json`; contract snapshots:
`rust/fixtures/contracts/ai-embeddings.json` and `ai-onnx.json`.

## Module map

- `error` — `AiError` (dimension/provider mismatch, host unreachable, FK
  violation, DB/backend/IO) mirroring the TS error messages.
- `interfaces` / `fallback` — `EmbeddingService`, `EmbeddingTask`,
  `InferenceService`, `GenerateResult`, and no-op fallbacks.
- `vector_store` — `BlobVectorStore` (canonical `symbol_embeddings` BLOB table
  + `embedding_meta`, brute-force cosine search, provider matching).
- `vec_extension` — `Vec0Index` compatibility wrapper for the optional
  `vec_symbol_embeddings` vec0 table.
- `embedding_pipeline` — `EmbeddingPipeline` (`DEFAULT_BATCH_SIZE = 50`,
  breaker in `server_state.embedding_breaker`, stale-symbol protection).
- `inference_cache` / `cached_inference` — `InferenceCache`,
  `CachedInferenceService` (legacy + budgeted key shapes).
- `onnx` *(feature `onnx`)* — ONNX-compatible pipeline seam + sidecar adapter.
