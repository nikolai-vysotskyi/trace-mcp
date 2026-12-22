// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Cross-cutting contract snapshot for the default-build AI foundation:
//! Float32 LE BLOB bytes, embedding text building, cache keys, vec0 rebuild
//! thresholds, SQL identifier validation and breaker JSON.

use serde_json::json;
use trace_ai::{
    build_embedding_text, cache_key, decode_embedding, encode_embedding, is_safe_sqlite_identifier,
    prompt_hash, should_rebuild_vec_index, EmbeddingBreakerState, SymbolEmbeddingInput,
};

#[test]
fn ai_embeddings_contract_snapshot() {
    let vector = [0.1f32, 0.2, 0.3, 0.4];
    let blob = encode_embedding(&vector);
    let hex: String = blob.iter().map(|byte| format!("{byte:02X}")).collect();
    let roundtrip: Vec<f64> = decode_embedding(&blob).into_iter().map(f64::from).collect();

    let fixture_path = trace_testkit::fixture_path("wp-j/embedding-fixture.json");
    let raw = std::fs::read_to_string(&fixture_path).expect("read wp-j fixture");
    let fixture: serde_json::Value = serde_json::from_str(&raw).expect("parse wp-j fixture");
    let fixture_texts: Vec<serde_json::Value> = fixture["symbols"]
        .as_array()
        .expect("fixture symbols")
        .iter()
        .map(|symbol| {
            let input = SymbolEmbeddingInput {
                name: symbol["name"].as_str().unwrap().to_string(),
                fqn: symbol["fqn"].as_str().map(str::to_string),
                kind: symbol["kind"].as_str().unwrap().to_string(),
                signature: symbol["signature"].as_str().map(str::to_string),
                summary: symbol["summary"].as_str().map(str::to_string),
            };
            json!({
                "symbol_id": symbol["symbol_id"],
                "text": build_embedding_text(&input),
            })
        })
        .collect();

    let vec_decisions: Vec<serde_json::Value> = [
        (0usize, 100usize),
        (999, 0),
        (1000, 0),
        (1000, 3999),
        (1000, 4001),
        (1500, 4500),
    ]
    .into_iter()
    .map(|(orphans, live)| {
        json!({
            "orphans": orphans,
            "live": live,
            "rebuild": should_rebuild_vec_index(orphans, live),
        })
    })
    .collect();

    let accepted_identifiers = ["vec_symbol_embeddings", "_foo_123", "a"]
        .into_iter()
        .map(|name| json!({"name": name, "safe": is_safe_sqlite_identifier(name)}))
        .collect::<Vec<_>>();
    let rejected_identifiers = [
        "x; DROP TABLE users; --",
        "x` DROP TABLE users --",
        "x\"; DROP TABLE users; --",
        "x' OR '1'='1",
        "has space",
        "has\"quote",
        "1leading_digit",
        "",
    ]
    .into_iter()
    .map(|name| json!({"name": name, "safe": is_safe_sqlite_identifier(name)}))
    .collect::<Vec<_>>();

    let breaker = EmbeddingBreakerState {
        disabled_until_ms: 1_700_000_600_000,
        consecutive_failures: 2,
        last_failure_at: 1_700_000_000_000,
        last_error: Some("backend down".to_string()),
    };
    let breaker_json = serde_json::to_string(&breaker).unwrap();

    let contract = json!({
        "embedding_blob": {
            "bytes": blob.len(),
            "hex": hex,
            "roundtrip": roundtrip,
        },
        "embedding_texts": fixture_texts,
        "inference_cache": {
            "legacy_key": cache_key("model-a", "prompt-1", None),
            "budget_100_key": cache_key("model-a", "prompt-1", Some(100)),
            "prompt_hash": prompt_hash("prompt-1"),
        },
        "vec_rebuild": vec_decisions,
        "safe_identifiers": {
            "accepted": accepted_identifiers,
            "rejected": rejected_identifiers,
        },
        "breaker_state": {
            "json": breaker_json,
            "value": serde_json::from_str::<serde_json::Value>(&breaker_json).unwrap(),
        },
    });

    trace_testkit::assert_contract_matches("ai-embeddings.json", &contract);
}
