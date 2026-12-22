# WP-J — AI / embeddings fixtures

This directory holds fixtures owned by WP-J (the feature-gated `trace-ai`
crate):

- `embedding-fixture.json` — three source symbols plus the exact texts the TS
  `buildEmbeddingText` contract produces (`kind`, `fqn ?? name`, non-empty
  `signature`, non-empty `summary`, joined by single spaces).

Contract snapshots live in `../contracts/`:

- `ai-embeddings.json` — default-build vectors: Float32 LE BLOB bytes, cache
  keys/hashes, E5 prefixing, vec0 rebuild thresholds and breaker JSON.
- `ai-onnx.json` — feature-gated ONNX/sidecar test vectors (run with
  `--features onnx`).

Refresh only WP-J snapshots with `UPDATE_CONTRACTS=1 cargo test -p trace-ai`
(and `--features onnx --test onnx_feature`).
