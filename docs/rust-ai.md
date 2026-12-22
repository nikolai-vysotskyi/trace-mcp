---
layout: default
title: "Rust AI / embeddings foundation (WP-J)"
description: "Enablement, v37-compatible embedding storage, lazy pipeline semantics and known gaps for the feature-gated trace-ai crate."
noindex: true
---

# Rust AI / embeddings foundation (WP-J)

Status: foundation crate `rust/crates/trace-ai` (work package **WP-J**).
The TypeScript implementation (`src/ai/*`) remains the reference/fallback.
All AI/embeddings functionality in Rust is **behind Cargo features, default
OFF**; the default workspace build/test links no ONNX runtime and downloads no
model.

## How to enable

```bash
cd rust

# Default build/test: pure Rust, no ONNX, no native extension loading.
cargo test -p trace-ai

# Optional ONNX-compatible seam (trait + JSON sidecar adapter; no native ONNX
# runtime is linked and nothing is downloaded).
cargo test -p trace-ai --features onnx

# Optional sqlite-vec loading: lets Vec0Index::try_create load a shared library
# from TRACE_MCP_SQLITE_VEC_PATH (entry point sqlite3_vec_init).
cargo test -p trace-ai --features sqlite-vec

# Consumer opt-in: trace-cli has an optional `ai` feature wiring trace-ai
# (no CLI subcommand consumes it yet; reserved for the embed_repo/AI WP).
cargo build -p trace-cli --features ai
```

Environment knobs:

- `TRACE_MCP_SQLITE_VEC_PATH` — path to a sqlite-vec shared library (only read
  when the `sqlite-vec` feature is compiled; unset/empty keeps brute force).
- `TRACE_MCP_ONNX_DTYPE` — `fp32|fp16|q8|int8|uint8|q4|q4f16|bnb4` (default `q8`).
- `TRACE_MCP_ONNX_ARENA` — `tuned|default` (default `tuned` → sidecar session
  options `{"enableMemPattern": false}`).

## What is implemented (TS parity)

### Vector store (schema v37 compatible)

`BlobVectorStore` mirrors `src/ai/vector-store.ts`:

- Tables `symbol_embeddings(symbol_id INTEGER PRIMARY KEY REFERENCES symbols(id)
  ON DELETE CASCADE, embedding BLOB NOT NULL)` and
  `embedding_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)` — exact v37 DDL
  (created with `IF NOT EXISTS` if needed, never altering schema).
- `embedding` is raw little-endian `f32` bytes (`4 * dim`; e.g. `[0.1, 0.2,
  0.3, 0.4]` → `CDCCCC3DCDCC4C3E9A99993ECDCCCC3E`).
- `embedding_meta` keys `model`, `dim` (decimal string), optional `provider`.
- Brute-force cosine similarity (higher = better); top-`limit` ordering matches
  the TS min-heap replacement rule; wrong-dimension query → `[]`; zero-norm
  query → `[]`; wrong-dimension insert fails with `DimensionMismatch` once meta
  is stamped; before stamping any dimension is accepted.
- `set_meta` / `get_meta` (legacy missing `provider` → `None`), `clear` keeps
  metadata, `check_provider_match` (legacy provider absent → `Ok`; mismatch
  reports stored/active identities).

### Optional sqlite-vec (`vec_symbol_embeddings`)

`Vec0Index` mirrors `src/ai/vec-extension.ts` without making sqlite-vec a
requirement:

- Table name `vec_symbol_embeddings`, DDL
  `vec0(symbol_id integer primary key, embedding float[dim] distance_metric=cosine)`.
- Search returns `1 - distance` similarity; vec0 errors or absence return
  `None` and `BlobVectorStore::search` falls back to brute force.
- Upsert is DELETE+INSERT (vec0 rejects `INSERT OR REPLACE`); batch delete
  chunks `IN (...)` lists at 900 ids.
- Orphan/missing reconciliation on open: orphan counts are computed against
  `symbols`, missing counts against `symbol_embeddings`; if live vectors are 0
  and orphans exist the accelerator is dropped; rebuild (DROP + full backfill)
  when `orphans >= 1000` and `orphans / (live + orphans) >= 0.2` (GH#1447),
  otherwise prune orphans and backfill missing rows in 1000-row chunks.
- `is_safe_sqlite_identifier` enforces the TS `^[a-zA-Z_][a-zA-Z0-9_]*$`
  allow-list before any identifier is interpolated into SQL.
- `Vec0Index::try_create` uses the accelerator when the connection already has
  `vec_version()`; with the `sqlite-vec` feature it may load
  `TRACE_MCP_SQLITE_VEC_PATH`. The default build never calls
  `load_extension`.

### Lazy embedding pipeline

`EmbeddingPipeline` mirrors `src/ai/embedding-pipeline.ts`:

- `DEFAULT_BATCH_SIZE = 50`, `FAILURE_THRESHOLD = 2`, `COOLDOWN_MS = 10 min`,
  breaker persisted under `server_state.embedding_breaker` with camelCase JSON
  fields (`disabledUntilMs`, `consecutiveFailures`, `lastFailureAt`,
  `lastError`).
- `index_unembedded` skips while a run is in flight, while an open cooldown is
  active, and respects persisted cooldown across instances.
- Embedding text = `kind`, `fqn ?? name`, non-empty `signature`, non-empty
  `summary`, joined by single spaces.
- Stale-symbol protection: after a provider round trip, a vector is stored only
  if the symbol still exists and still produces the exact embedded text; FK
  violations from symbols deleted mid-flight are treated as stale and skipped.
- Provider/model/dim change: default drops vectors and re-stamps meta; strict
  mode (`auto_rebuild_on_provider_mismatch = false`) returns `ProviderMismatch`
  and leaves the index intact; legacy indexes missing `provider` are accepted
  and backfilled without clearing.
- Host-unreachable errors trip the breaker immediately when no batch has
  succeeded in the process; other failures trip after two consecutive failed
  batches, extend cooldown while already tripped, and reset on any successful
  batch. `reset_circuit_breaker` clears persisted state for explicit runs.
- Dimension-mismatch diagnostics track "all failures this run were mismatches".
- `reindex_all` clears vectors, re-stamps meta when `dim > 0`, resets the
  breaker and drains the backlog.

### Inference cache

`InferenceCache` / `CachedInferenceService` mirror `src/ai/inference-cache.ts`
and `src/ai/cached-inference.ts`:

- Legacy key `sha256(model + "\0" + prompt)`; budgeted key
  `sha256(model + "\0" + maxTokens + "\0" + prompt)`; `prompt_hash =
  sha256(prompt)`.
- `INSERT OR REPLACE` with `created_at = datetime('now')`, `ttl_days = 90`;
  reads/eviction filter `datetime(created_at, '+' || ttl_days || ' days') >
  datetime('now')` (`<=` for eviction).
- Cached reads report `finish_reason = stop`; empty responses are not cached;
  `invalidate` deletes one entry.

### Optional ONNX seam (`--features onnx`)

- `OnnxEmbeddingService` mirrors `src/ai/onnx.ts`: one batched pipeline call for
  N texts, `pooling: mean` + `normalize: true`, E5 `query:`/`passage:` prefixes
  (`is_e5_model` / `apply_e5_prefix`), `split_pipe_output` accepting tensor
  `[N, D]`, per-text row arrays and bare single outputs, truncation to
  configured dimensions, per-text fallback on batch error/bad shape, empty
  batch is a no-op.
- `OnnxDtype`/`OnnxArenaMode` parsing and env resolution, default model
  `Xenova/all-MiniLM-L6-v2`, default dimensions `384`, default dtype `q8`.
- `OnnxProvider` config facade exposes `session_options()` and constructs
  `OnnxEmbeddingService` over any `OnnxPipeline`.
- `SidecarPipeline` implements `OnnxPipeline` by spawning a JSON-over-stdio
  process per extraction call:
  - stdin: `{"model","dtype","sessionOptions","inputs":[…],"options":{"pooling":"mean","normalize":true}}`
  - stdout: `{"rows":[[f32,…],…]}` or `{"data":[f32,…],"dims":[n,d]}`
  - non-zero exit or invalid JSON returns `AiError::Backend`.

## Contract snapshots and fixtures

- `rust/fixtures/wp-j/embedding-fixture.json` — 3 symbols + expected embedding
  texts.
- `rust/fixtures/contracts/ai-embeddings.json` — Float32 LE BLOB hex/roundtrip,
  embedding texts, cache keys/hashes, vec0 rebuild decisions, identifier
  allow-list cases, breaker JSON.
- `rust/fixtures/contracts/ai-onnx.json` — dtype names, E5 cases, session
  options, shape splitting.
- Refresh only these snapshots with `UPDATE_CONTRACTS=1 cargo test -p trace-ai`
  (and `--features onnx --test onnx_feature`).

## Known gaps / deliberate deferrals

1. **No native ONNX runtime linked.** `OnnxPipeline` is the seam; a future `ort`
   implementation can replace `SidecarPipeline` without changing pipeline
   semantics. Model download, caching, tokenizer behavior and transformers.js
   bit-level parity are not ported.
2. **Synchronous traits.** The TS async provider interfaces are synchronous in
   Rust (runtime-agnostic); there is no `AbortSignal`/cancellation plumbing —
   callers should run calls on a blocking pool and cancel at batch boundaries.
3. **No network providers.** OpenAI/Ollama/Anthropic/Voyage/Gemini/Vertex/etc.
   clients, retry/backoff, quota breaker, cloud consent warning, tracker/
   telemetry and reranker are not ported.
4. **No background integration.** No daemon scheduler/`embed_repo` MCP tool,
   progress events, logging, summarization pipeline, `embed-watermarks.json`,
   embedding drift canary, `verifyIndex` embedding-provider check, or
   summary-rewrite vector invalidation. `check_provider_match` is available for
   a future verify integration.
5. **sqlite-vec runtime path untested without the extension.** Pure helpers,
   absent-extension fallback and feature compilation are tested; the actual
   vec0 ANN/reconcile path requires a sqlite-vec library. The extension binary
   is not vendored, and `sqlite-vec` stays disabled by default.
6. **`domain_embeddings` remains dormant** (no TS runtime reads/writes found in
   `src/`); only `symbol_embeddings` is handled. No schema version change is
   introduced — everything uses existing v37 tables/lazy tables.
7. **No mixed-runtime issue beyond existing store rules.** Vector BLOBs are
   written explicitly little-endian for portability; TS `Buffer.from(new
   Float32Array(vector).buffer)` matches on little-endian targets.
