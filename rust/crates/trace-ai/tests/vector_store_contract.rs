// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! BlobVectorStore contract tests: v37 BLOB encoding, cosine ordering,
//! metadata/dimension guards, provider-mismatch checks, FK cascade, and the
//! optional sqlite-vec compatibility/rebuild helpers.

mod common;

use common::seed_symbols;
use trace_ai::{
    decode_embedding, encode_embedding, is_safe_sqlite_identifier, should_rebuild_vec_index,
    BlobVectorStore, EmbeddingMeta, ProviderCheckResult, ProviderIdentity, Vec0Index,
    VecReconcileResult, VEC_TABLE_NAME,
};
use trace_store::Store;

#[test]
fn blob_format_is_little_endian_float32() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    vectors.insert(1, &[0.1, 0.2, 0.3, 0.4]).unwrap();

    let (bytes, hex): (i64, String) = conn
        .query_row(
            "SELECT LENGTH(embedding), hex(embedding) FROM symbol_embeddings WHERE symbol_id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(bytes, 16);
    assert_eq!(hex, "CDCCCC3DCDCC4C3E9A99993ECDCCCC3E");

    let blob: Vec<u8> = conn
        .query_row(
            "SELECT embedding FROM symbol_embeddings WHERE symbol_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(encode_embedding(&[0.1, 0.2, 0.3, 0.4]), blob);
    assert_eq!(
        decode_embedding(&blob),
        vec![0.1f32, 0.2f32, 0.3f32, 0.4f32]
    );
}

#[test]
fn search_orders_by_cosine_and_respects_limit_and_zero_query() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    vectors.insert(1, &[0.9, 0.1, 0.0]).unwrap();
    vectors.insert(2, &[0.0, 1.0, 0.0]).unwrap();
    vectors.insert(3, &[-1.0, 0.0, 0.0]).unwrap();
    assert_eq!(vectors.count().unwrap(), 3);

    let results = vectors.search(&[1.0, 0.0, 0.0], 3).unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].id, 1);
    assert_eq!(results[1].id, 2);
    assert_eq!(results[2].id, 3);
    assert!(results[0].score > results[1].score);
    assert!(results[2].score < 0.0);

    let limited = vectors.search(&[1.0, 0.0, 0.0], 1).unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, 1);

    assert!(vectors.search(&[0.0, 0.0, 0.0], 5).unwrap().is_empty());
    assert!(vectors.search(&[1.0, 0.0, 0.0], 0).unwrap().is_empty());
}

#[test]
fn insert_or_replace_updates_existing_embedding_and_delete_removes() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    vectors.insert(1, &[1.0, 0.0, 0.0]).unwrap();
    vectors.insert(1, &[0.0, 1.0, 0.0]).unwrap();
    assert_eq!(vectors.count().unwrap(), 1);
    let results = vectors.search(&[0.0, 1.0, 0.0], 1).unwrap();
    assert_eq!(results[0].id, 1);
    assert!((results[0].score - 1.0).abs() < 1e-5);

    vectors.delete(1).unwrap();
    assert_eq!(vectors.count().unwrap(), 0);
    assert!(vectors.search(&[1.0, 0.0, 0.0], 5).unwrap().is_empty());
}

#[test]
fn meta_and_dimension_guards_match_ts() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    // Before meta is stamped any dimension is accepted.
    vectors.insert(1, &[0.1, 0.2]).unwrap();
    vectors.insert(2, &[0.1, 0.2, 0.3, 0.4]).unwrap();
    vectors.clear().unwrap();

    vectors.set_meta("model-a", 3, None).unwrap();
    assert_eq!(
        vectors.get_meta().unwrap(),
        Some(EmbeddingMeta {
            model: "model-a".to_string(),
            dim: 3,
            provider: None,
        })
    );

    assert!(vectors.insert(1, &[1.0, 0.0, 0.0]).is_ok());
    let err = vectors.insert(2, &[0.1, 0.2]).unwrap_err();
    assert!(err.is_dimension_mismatch());
    assert!(err.to_string().contains("expected 3, got 2"));
    assert!(vectors.insert(3, &[1.0, 0.0, 0.0, 0.0]).is_err());

    // Wrong-dim searches return [] instead of mixing embedding spaces.
    assert_eq!(vectors.search(&[1.0, 0.0, 0.0], 5).unwrap().len(), 1);
    assert!(vectors.search(&[1.0, 0.0], 5).unwrap().is_empty());
    assert!(vectors.search(&[1.0, 0.0, 0.0, 0.0], 5).unwrap().is_empty());

    // clear() wipes vectors but keeps meta until reset.
    vectors.clear().unwrap();
    assert_eq!(vectors.count().unwrap(), 0);
    assert_eq!(vectors.get_meta().unwrap().unwrap().model, "model-a");

    // setMeta updates the cached dim for subsequent validation.
    vectors.set_meta("model-b", 2, Some("ollama")).unwrap();
    assert!(vectors.insert(1, &[1.0, 0.0]).is_ok());
    assert!(vectors.insert(2, &[1.0, 0.0, 0.0]).is_err());
    assert_eq!(
        vectors.get_meta().unwrap(),
        Some(EmbeddingMeta {
            model: "model-b".to_string(),
            dim: 2,
            provider: Some("ollama".to_string()),
        })
    );
}

#[test]
fn provider_match_checks_cover_legacy_and_mismatch() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    // No meta yet.
    let active = ProviderIdentity {
        provider: "openai".to_string(),
        model: "m".to_string(),
    };
    assert_eq!(
        vectors.check_provider_match(&active).unwrap(),
        ProviderCheckResult::NoIndex
    );

    // Legacy index without provider column is accepted.
    vectors.set_meta("legacy", 3, None).unwrap();
    assert_eq!(
        vectors.check_provider_match(&active).unwrap(),
        ProviderCheckResult::Ok
    );

    // Matching provider/model is ok.
    vectors.set_meta("m", 3, Some("openai")).unwrap();
    assert_eq!(
        vectors.check_provider_match(&active).unwrap(),
        ProviderCheckResult::Ok
    );

    // Different provider reports mismatch with both identities.
    let ollama = ProviderIdentity {
        provider: "ollama".to_string(),
        model: "m".to_string(),
    };
    assert_eq!(
        vectors.check_provider_match(&ollama).unwrap(),
        ProviderCheckResult::Mismatch {
            stored: ProviderIdentity {
                provider: "openai".to_string(),
                model: "m".to_string(),
            },
            active: ollama,
        }
    );
}

#[test]
fn foreign_key_cascade_removes_embedding_with_symbol() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    vectors.set_meta("m", 3, None).unwrap();
    vectors.insert(1, &[1.0, 0.0, 0.0]).unwrap();
    conn.execute("DELETE FROM symbols WHERE id = 1", [])
        .unwrap();
    assert_eq!(vectors.count().unwrap(), 0);
}

#[test]
fn vec0_helpers_and_absent_extension_fallback() {
    assert!(is_safe_sqlite_identifier("vec_symbol_embeddings"));
    assert!(is_safe_sqlite_identifier("_foo_123"));
    assert!(!is_safe_sqlite_identifier("x; DROP TABLE users; --"));
    assert!(!is_safe_sqlite_identifier("has space"));
    assert!(!is_safe_sqlite_identifier("1leading_digit"));
    assert!(!is_safe_sqlite_identifier(""));

    assert!(!should_rebuild_vec_index(0, 100));
    assert!(!should_rebuild_vec_index(999, 0));
    assert!(should_rebuild_vec_index(1000, 0));
    // 1000 / (1000 + 3999) >= 0.2 -> rebuild.
    assert!(should_rebuild_vec_index(1000, 3999));
    // 1000 / (1000 + 4001) < 0.2 -> prune/backfill instead.
    assert!(!should_rebuild_vec_index(1000, 4001));
    assert!(should_rebuild_vec_index(1500, 4500));

    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    match Vec0Index::try_create(conn) {
        None => {
            assert!(!vectors.has_vec_index());
            assert_eq!(
                vectors.reconcile_vec_index(Some(3)),
                VecReconcileResult::default()
            );
        }
        Some(index) => {
            assert!(vectors.has_vec_index());
            assert_eq!(index.table_name(), VEC_TABLE_NAME);
            // Without any canonical vectors, reconcile must not throw.
            let result = vectors.reconcile_vec_index(Some(3));
            assert!(!result.rebuilt || result.pruned == 0);
        }
    }
}
