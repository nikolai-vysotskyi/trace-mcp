// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! InferenceCache and CachedInferenceService contract tests.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use trace_ai::{
    cache_key, prompt_hash, AiResult, CachedInferenceService, FinishReason, GenerateOptions,
    GenerateResult, InferenceCache, InferenceService,
};
use trace_store::Store;

struct MockInference {
    calls: Cell<usize>,
    responses: RefCell<VecDeque<String>>,
}

impl MockInference {
    fn new(responses: &[&str]) -> Self {
        Self {
            calls: Cell::new(0),
            responses: RefCell::new(responses.iter().map(|s| s.to_string()).collect()),
        }
    }
}

impl InferenceService for MockInference {
    fn generate(&self, _prompt: &str, _options: &GenerateOptions) -> AiResult<String> {
        self.calls.set(self.calls.get() + 1);
        Ok(self
            .responses
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| "default response".to_string()))
    }
}

#[test]
fn cache_keys_and_prompt_hash_match_contract() {
    assert_eq!(
        cache_key("model-a", "prompt-1", None),
        "231febd78820075a09f6257f78d22427a25bb78858044f18e4bcdd3fb4591ca3"
    );
    assert_eq!(
        cache_key("model-a", "prompt-1", Some(100)),
        "e875cd6e9d87a42dea36992078608a76c1f7686268da36cf00f5d0d038057d17"
    );
    assert_eq!(
        prompt_hash("prompt-1"),
        "7ed65932e8020d4d9f9f6a3685dd16ea62b9bd0477726edcf734750de827e343"
    );
    assert_eq!(
        cache_key("text-embedding-3-small", "hello", None),
        "29bfe86fae8f7938f129feef85e2889c2d11c9a04226cf027ab517dd85c653f7"
    );
    assert_eq!(
        cache_key("text-embedding-3-small", "hello", Some(5)),
        "ff5be59b053f655c7e8e72d97125233df52c68c391c32dfd24d3b4ffb1ee52fc"
    );
}

#[test]
fn set_get_models_overwrite_and_delete() {
    let store = Store::open_in_memory().unwrap();
    let cache = InferenceCache::new(store.connection());

    assert_eq!(cache.get("model-a", "prompt-1", None).unwrap(), None);
    cache
        .set("model-a", "prompt-1", "response-1", None)
        .unwrap();
    assert_eq!(
        cache.get("model-a", "prompt-1", None).unwrap().as_deref(),
        Some("response-1")
    );

    cache
        .set("model-b", "prompt-1", "response-b", None)
        .unwrap();
    assert_eq!(
        cache.get("model-a", "prompt-1", None).unwrap().as_deref(),
        Some("response-1")
    );
    assert_eq!(
        cache.get("model-b", "prompt-1", None).unwrap().as_deref(),
        Some("response-b")
    );

    cache.set("model-a", "prompt-1", "new", None).unwrap();
    assert_eq!(
        cache.get("model-a", "prompt-1", None).unwrap().as_deref(),
        Some("new")
    );

    cache.delete("model-a", "prompt-1", None).unwrap();
    assert_eq!(cache.get("model-a", "prompt-1", None).unwrap(), None);
}

#[test]
fn budget_is_part_of_the_cache_key_and_legacy_rows_stay_readable() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    let cache = InferenceCache::new(conn);

    cache
        .set("model-a", "prompt-1", "short", Some(100))
        .unwrap();
    assert_eq!(
        cache
            .get("model-a", "prompt-1", Some(100))
            .unwrap()
            .as_deref(),
        Some("short")
    );
    assert_eq!(cache.get("model-a", "prompt-1", Some(1024)).unwrap(), None);
    cache
        .set("model-a", "prompt-1", "long", Some(1024))
        .unwrap();
    assert_eq!(
        cache
            .get("model-a", "prompt-1", Some(100))
            .unwrap()
            .as_deref(),
        Some("short")
    );
    assert_eq!(
        cache
            .get("model-a", "prompt-1", Some(1024))
            .unwrap()
            .as_deref(),
        Some("long")
    );
    // A budget-less read does not see budget-keyed entries.
    assert_eq!(cache.get("model-a", "prompt-1", None).unwrap(), None);

    // Legacy shape: insert the pre-budget key manually and read budget-less.
    let legacy_key = cache_key("model-a", "prompt-1", None);
    conn.execute(
        "INSERT INTO inference_cache (cache_key, model, prompt_hash, response, created_at, ttl_days) \
         VALUES (?1, 'model-a', ?2, 'legacy-response', datetime('now'), 90)",
        rusqlite::params![legacy_key, prompt_hash("prompt-1")],
    )
    .unwrap();
    assert_eq!(
        cache.get("model-a", "prompt-1", None).unwrap().as_deref(),
        Some("legacy-response")
    );
}

#[test]
fn evict_expired_removes_only_expired_rows() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    let cache = InferenceCache::new(conn);

    cache.set("model-a", "expired", "response", None).unwrap();
    conn.execute(
        "UPDATE inference_cache SET created_at = datetime('now', '-100 days')",
        [],
    )
    .unwrap();
    assert_eq!(cache.evict_expired().unwrap(), 1);
    assert_eq!(cache.get("model-a", "expired", None).unwrap(), None);

    cache
        .set("model-a", "fresh", "fresh-response", None)
        .unwrap();
    assert_eq!(cache.evict_expired().unwrap(), 0);
    assert_eq!(
        cache.get("model-a", "fresh", None).unwrap().as_deref(),
        Some("fresh-response")
    );
}

#[test]
fn cached_inference_service_hits_cache_per_budget_and_invalidates() {
    let store = Store::open_in_memory().unwrap();
    let cache = InferenceCache::new(store.connection());
    let inner = MockInference::new(&["summary text", "longer summary"]);
    let service = CachedInferenceService::new(&inner, &cache, "model-a");

    let opts = GenerateOptions {
        max_tokens: Some(100),
        temperature: None,
    };
    assert_eq!(service.generate("prompt-1", &opts).unwrap(), "summary text");
    assert_eq!(inner.calls.get(), 1);

    // Cache hit returns the same text without touching the inner service and
    // reports finish_reason = stop.
    let hit = service.generate_detailed("prompt-1", &opts).unwrap();
    assert_eq!(
        hit,
        GenerateResult {
            text: "summary text".to_string(),
            finish_reason: Some(FinishReason::Stop),
            raw_finish_reason: None,
        }
    );
    assert_eq!(inner.calls.get(), 1);

    // Different output budget misses the cache.
    let long_opts = GenerateOptions {
        max_tokens: Some(1024),
        temperature: None,
    };
    assert_eq!(
        service.generate("prompt-1", &long_opts).unwrap(),
        "longer summary"
    );
    assert_eq!(inner.calls.get(), 2);

    // Invalidate forces the next call through the inner service.
    service.invalidate("prompt-1", Some(100)).unwrap();
    assert_eq!(
        service.generate("prompt-1", &opts).unwrap(),
        "default response"
    );
    assert_eq!(inner.calls.get(), 3);
}

#[test]
fn cached_service_does_not_cache_empty_responses() {
    let store = Store::open_in_memory().unwrap();
    let cache = InferenceCache::new(store.connection());
    let inner = MockInference::new(&["", "usable"]);
    let service = CachedInferenceService::new(&inner, &cache, "model-a");
    let opts = GenerateOptions::default();

    assert_eq!(service.generate("p", &opts).unwrap(), "");
    assert_eq!(cache.get("model-a", "p", None).unwrap(), None);
    assert_eq!(service.generate("p", &opts).unwrap(), "usable");
    assert_eq!(
        cache.get("model-a", "p", None).unwrap().as_deref(),
        Some("usable")
    );
    assert_eq!(service.generate("p", &opts).unwrap(), "usable");
    assert_eq!(inner.calls.get(), 2);
}
