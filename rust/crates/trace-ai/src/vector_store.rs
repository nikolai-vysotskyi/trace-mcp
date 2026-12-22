// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! BLOB-based vector store compatible with the v37 index schema.
//!
//! Mirrors `src/ai/vector-store.ts`:
//! - canonical vectors live in `symbol_embeddings(symbol_id, embedding)` as
//!   little-endian `f32` bytes (`4 * dim` bytes per row);
//! - `embedding_meta` stores `model`, `dim` (decimal string) and optional
//!   `provider`;
//! - search is brute-force cosine similarity (higher = better), accelerated by
//!   the optional sqlite-vec `vec_symbol_embeddings` vec0 table when available;
//! - `Vec0Index` orphans/missing rows are reconciled on open, rebuilding the
//!   accelerator when mass drift exceeds the GH#1447 thresholds.

use std::cell::Cell;

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{AiError, AiResult};
use crate::vec_extension::{Vec0Index, VEC_TABLE_NAME};

/// Fraction of the accelerator that may be orphans before reconciliation
/// rebuilds it (DROP + full backfill) instead of pruning row by row.
pub const VEC_REBUILD_ORPHAN_RATIO: f64 = 0.2;

/// Absolute orphan floor for the rebuild-vs-prune decision.
pub const VEC_REBUILD_MIN_ORPHANS: usize = 1000;

/// Pure rebuild-vs-prune decision for the vec0 reconciler (GH#1447).
pub fn should_rebuild_vec_index(orphans: usize, live: usize) -> bool {
    if orphans < VEC_REBUILD_MIN_ORPHANS {
        return false;
    }
    orphans as f64 / (live + orphans) as f64 >= VEC_REBUILD_ORPHAN_RATIO
}

const CREATE_TABLES: &str = "\
CREATE TABLE IF NOT EXISTS symbol_embeddings (
  symbol_id INTEGER PRIMARY KEY REFERENCES symbols(id) ON DELETE CASCADE,
  embedding BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS embedding_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);";

/// One similarity-search hit (`id` = `symbols.id`).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorHit {
    /// `symbols.id`.
    pub id: i64,
    /// Cosine similarity (higher is better).
    pub score: f64,
}

/// Stamped metadata for the vectors in `symbol_embeddings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingMeta {
    /// Model that produced the vectors.
    pub model: String,
    /// Vector dimensionality.
    pub dim: usize,
    /// Provider that produced the vectors (legacy indexes omit it).
    pub provider: Option<String>,
}

/// Active `(provider, model)` identity used by [`BlobVectorStore::check_provider_match`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIdentity {
    /// Provider identifier.
    pub provider: String,
    /// Model identifier.
    pub model: String,
}

/// Result of comparing the stamped provider/model with the active config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderCheckResult {
    /// Stored and active identities match, or legacy index without provider.
    Ok,
    /// No vectors/meta have been stamped.
    NoIndex,
    /// Provider/model differ from the active configuration.
    Mismatch {
        /// Identity that built the index.
        stored: ProviderIdentity,
        /// Currently configured identity.
        active: ProviderIdentity,
    },
}

/// Result of reconciling the vec0 accelerator against `symbol_embeddings`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VecReconcileResult {
    /// Orphan accelerator rows removed (or discarded by a rebuild).
    pub pruned: usize,
    /// Missing accelerator rows backfilled.
    pub backfilled: usize,
    /// True when the accelerator was dropped and fully backfilled.
    pub rebuilt: bool,
}

/// Encode a vector as little-endian `f32` bytes (the on-disk BLOB format).
pub fn encode_embedding(vector: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Decode little-endian `f32` BLOB bytes into a vector.
pub fn decode_embedding(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}

/// SQLite-backed vector store compatible with the TS `BlobVectorStore`.
pub struct BlobVectorStore<'a> {
    conn: &'a Connection,
    cached_dim: Cell<Option<usize>>,
    vec: Option<Vec0Index<'a>>,
}

impl<'a> BlobVectorStore<'a> {
    /// Open the store over an existing index connection. Creates the two
    /// embedding tables if missing, loads stamped metadata, and reconciles the
    /// optional vec0 accelerator (never failing on vec0).
    pub fn new(conn: &'a Connection) -> AiResult<Self> {
        conn.execute_batch(CREATE_TABLES)?;
        let meta = read_meta(conn)?;
        let store = Self {
            conn,
            cached_dim: Cell::new(meta.as_ref().map(|m| m.dim)),
            vec: Vec0Index::try_create(conn),
        };
        store.sync_vec_index();
        Ok(store)
    }

    /// True when the optional sqlite-vec accelerator is available on this
    /// connection.
    pub fn has_vec_index(&self) -> bool {
        self.vec.is_some()
    }

    fn sync_vec_index(&self) {
        let Some(_) = self.vec else { return };
        let dim = self
            .cached_dim
            .get()
            .or_else(|| self.peek_dim().ok().flatten());
        if let Some(dim) = dim {
            let _ = self.reconcile_vec_index(Some(dim));
        }
    }

    /// Infer dimensionality from the first stored BLOB (bytes / 4).
    fn peek_dim(&self) -> AiResult<Option<usize>> {
        let row: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT embedding FROM symbol_embeddings LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(AiError::from_sqlite)?;
        Ok(row.map(|blob| blob.len() / 4))
    }

    /// Reconcile the vec0 accelerator against the canonical BLOB table.
    /// Never throws: the BLOB table remains canonical and search falls back to
    /// brute force.
    pub fn reconcile_vec_index(&self, dim: Option<usize>) -> VecReconcileResult {
        let mut result = VecReconcileResult::default();
        let Some(vec) = &self.vec else {
            return result;
        };
        let Some(dim) = dim
            .or_else(|| self.cached_dim.get())
            .or_else(|| self.peek_dim().ok().flatten())
        else {
            return result;
        };

        let live = self.count().unwrap_or(0);
        if live == 0 {
            // No live vectors: any accelerator row is an orphan (e.g. every
            // symbol was deleted while vec0 survived). Drop it so stale ids
            // cannot pollute ANN top-k; it is recreated lazily on next insert.
            if vec.count_orphans() > 0 {
                vec.clear();
                result.rebuilt = true;
            }
            return result;
        }

        let orphans = vec.count_orphans().max(0) as usize;
        let missing = vec.count_missing();
        if orphans == 0 && missing == 0 {
            return result;
        }
        if should_rebuild_vec_index(orphans, live) {
            // Mass-delete bloat: row-by-row DELETEs leave dead weight in vec0
            // shadow chunks (GH#1447); DROP + full backfill compacts them.
            vec.clear();
            result.rebuilt = true;
            result.pruned = orphans;
            result.backfilled = self.backfill_all(vec, dim);
            return result;
        }
        if orphans > 0 {
            result.pruned = vec.prune_orphans();
        }
        result.backfilled = if missing < 0 {
            self.backfill_all(vec, dim)
        } else {
            self.backfill_missing(vec, dim, live)
        };
        result
    }

    /// Full refill from the canonical table in 1000-row chunks.
    fn backfill_all(&self, vec: &Vec0Index<'_>, dim: usize) -> usize {
        const CHUNK: i64 = 1000;
        let mut inserted = 0usize;
        let mut offset = 0i64;
        loop {
            let rows = match self.conn.prepare(
                "SELECT symbol_id, embedding FROM symbol_embeddings \
                 ORDER BY symbol_id LIMIT ?1 OFFSET ?2",
            ) {
                Ok(mut stmt) => stmt
                    .query_map(params![CHUNK, offset], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
                    })
                    .map(|mapped| mapped.collect::<rusqlite::Result<Vec<_>>>()),
                Err(e) => Err(e),
            };
            let chunk = match rows {
                Ok(Ok(chunk)) => chunk,
                _ => break,
            };
            if chunk.is_empty() {
                break;
            }
            vec.backfill(&chunk, dim);
            inserted += chunk.len();
            offset += CHUNK;
        }
        inserted
    }

    /// Backfill only BLOB rows missing from vec0, paging by `LIMIT` (the
    /// missing set shrinks as rows land, so `OFFSET` would skip rows).
    fn backfill_missing(&self, vec: &Vec0Index<'_>, dim: usize, live: usize) -> usize {
        const CHUNK: i64 = 1000;
        let max_iters = (live as i64 + CHUNK - 1) / CHUNK + 1;
        let mut inserted = 0usize;
        for _ in 0..max_iters {
            let sql = format!(
                "SELECT symbol_id, embedding FROM symbol_embeddings \
                 WHERE symbol_id NOT IN (SELECT symbol_id FROM {VEC_TABLE_NAME}) LIMIT ?1"
            );
            let rows = self
                .conn
                .prepare(&sql)
                .and_then(|mut stmt| {
                    stmt.query_map([CHUNK], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
                    })
                    .map(|mapped| mapped.collect::<rusqlite::Result<Vec<_>>>())
                })
                .and_then(|res| res);
            let chunk = match rows {
                Ok(chunk) => chunk,
                Err(_) => return self.backfill_all(vec, dim),
            };
            if chunk.is_empty() {
                break;
            }
            vec.backfill(&chunk, dim);
            inserted += chunk.len();
        }
        inserted
    }

    /// Insert/replace one vector. Rejects wrong-dimensional vectors once meta
    /// has stamped `dim`.
    pub fn insert(&self, id: i64, vector: &[f32]) -> AiResult<()> {
        if let Some(expected) = self.cached_dim.get() {
            if vector.len() != expected {
                return Err(AiError::DimensionMismatch {
                    expected,
                    got: vector.len(),
                });
            }
        }
        let blob = encode_embedding(vector);
        self.conn
            .execute(
                "INSERT OR REPLACE INTO symbol_embeddings (symbol_id, embedding) VALUES (?1, ?2)",
                params![id, blob],
            )
            .map_err(AiError::from_sqlite)?;
        if let Some(vec) = &self.vec {
            vec.insert(id, &blob, vector.len());
        }
        Ok(())
    }

    /// Top-`limit` cosine-similarity search. Returns `[]` for a zero query,
    /// wrong-dimensional query, or empty store.
    pub fn search(&self, query: &[f32], limit: usize) -> AiResult<Vec<VectorHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        if let Some(expected) = self.cached_dim.get() {
            if query.len() != expected {
                return Ok(Vec::new());
            }
        }
        let query_norm = vec_norm(query);
        if query_norm == 0.0 {
            return Ok(Vec::new());
        }

        // Fast path: ANN via sqlite-vec when the extension is loaded.
        if let Some(vec) = &self.vec {
            let query_blob = encode_embedding(query);
            if let Some(hits) = vec.search(&query_blob, limit, query.len()) {
                return Ok(hits);
            }
        }

        // Brute-force scan with an in-memory top-K buffer (mirrors TS).
        let mut stmt = self
            .conn
            .prepare("SELECT symbol_id, embedding FROM symbol_embeddings")
            .map_err(AiError::from_sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(AiError::from_sqlite)?;

        let mut top: Vec<VectorHit> = Vec::new();
        let mut min_score = f64::NEG_INFINITY;
        for row in rows {
            let (id, blob) = row.map_err(AiError::from_sqlite)?;
            let embedding = decode_embedding(&blob);
            let sim = cosine_similarity(query, &embedding, query_norm);
            if top.len() < limit {
                top.push(VectorHit { id, score: sim });
                if top.len() == limit {
                    top.sort_by(|a, b| {
                        a.score
                            .partial_cmp(&b.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    min_score = top[0].score;
                }
            } else if sim > min_score {
                // Replace the current worst hit and keep the buffer ascending.
                top[0] = VectorHit { id, score: sim };
                top.sort_by(|a, b| {
                    a.score
                        .partial_cmp(&b.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                min_score = top[0].score;
            }
        }
        top.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(top)
    }

    /// Delete one symbol's embedding.
    pub fn delete(&self, id: i64) -> AiResult<()> {
        self.conn
            .execute("DELETE FROM symbol_embeddings WHERE symbol_id = ?1", [id])
            .map_err(AiError::from_sqlite)?;
        if let Some(vec) = &self.vec {
            vec.delete(id);
        }
        Ok(())
    }

    /// Number of stored vectors.
    pub fn count(&self) -> AiResult<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM symbol_embeddings", [], |row| {
                row.get(0)
            })
            .map_err(AiError::from_sqlite)?;
        Ok(count.max(0) as usize)
    }

    /// Wipe all vectors (keeps metadata; used when the embedding space changes
    /// and by `reindex_all`).
    pub fn clear(&self) -> AiResult<()> {
        self.conn
            .execute("DELETE FROM symbol_embeddings", [])
            .map_err(AiError::from_sqlite)?;
        if let Some(vec) = &self.vec {
            vec.clear();
        }
        Ok(())
    }

    /// Stamp `model`, `dim` and (when provided) `provider` in `embedding_meta`
    /// and update the cached dimensionality.
    pub fn set_meta(&self, model: &str, dim: usize, provider: Option<&str>) -> AiResult<()> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(AiError::from_sqlite)?;
        {
            let mut upsert = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO embedding_meta (key, value) VALUES (?1, ?2)",
                )
                .map_err(AiError::from_sqlite)?;
            upsert
                .execute(params!["model", model])
                .map_err(AiError::from_sqlite)?;
            upsert
                .execute(params!["dim", dim.to_string()])
                .map_err(AiError::from_sqlite)?;
            if let Some(provider) = provider {
                upsert
                    .execute(params!["provider", provider])
                    .map_err(AiError::from_sqlite)?;
            }
        }
        tx.commit().map_err(AiError::from_sqlite)?;
        self.cached_dim.set(Some(dim));
        Ok(())
    }

    /// Read stamped metadata, or `None` when never written/invalid.
    pub fn get_meta(&self) -> AiResult<Option<EmbeddingMeta>> {
        read_meta(self.conn)
    }

    /// Compare the index's `(provider, model)` with the active configuration.
    /// Legacy indexes lacking a provider are accepted (`Ok`) and backfilled on
    /// the next `embed_repo` run.
    pub fn check_provider_match(&self, active: &ProviderIdentity) -> AiResult<ProviderCheckResult> {
        let Some(stored) = self.get_meta()? else {
            return Ok(ProviderCheckResult::NoIndex);
        };
        let Some(stored_provider) = stored.provider.clone() else {
            return Ok(ProviderCheckResult::Ok);
        };
        if stored_provider == active.provider && stored.model == active.model {
            return Ok(ProviderCheckResult::Ok);
        }
        Ok(ProviderCheckResult::Mismatch {
            stored: ProviderIdentity {
                provider: stored_provider,
                model: stored.model,
            },
            active: active.clone(),
        })
    }
}

fn read_meta(conn: &Connection) -> AiResult<Option<EmbeddingMeta>> {
    let mut stmt = conn
        .prepare("SELECT key, value FROM embedding_meta WHERE key IN ('model', 'dim', 'provider')")
        .map_err(AiError::from_sqlite)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(AiError::from_sqlite)?;
    let mut count = 0usize;
    let mut model: Option<String> = None;
    let mut dim_str: Option<String> = None;
    let mut provider: Option<String> = None;
    for row in rows {
        let (key, value) = row.map_err(AiError::from_sqlite)?;
        count += 1;
        match key.as_str() {
            "model" => model = Some(value),
            "dim" => dim_str = Some(value),
            "provider" => provider = Some(value),
            _ => {}
        }
    }
    if count < 2 {
        return Ok(None);
    }
    let (Some(model), Some(dim_str)) = (model, dim_str) else {
        return Ok(None);
    };
    let Some(dim) = dim_str.parse::<usize>().ok().filter(|d| *d > 0) else {
        return Ok(None);
    };
    Ok(Some(EmbeddingMeta {
        model,
        dim,
        provider,
    }))
}

fn vec_norm(vector: &[f32]) -> f64 {
    let mut sum = 0.0f64;
    for value in vector {
        let v = f64::from(*value);
        sum += v * v;
    }
    sum.sqrt()
}

fn cosine_similarity(a: &[f32], b: &[f32], a_norm: f64) -> f64 {
    if a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut b_sum_sq = 0.0f64;
    for i in 0..a.len() {
        let av = f64::from(a[i]);
        let bv = f64::from(b[i]);
        dot += av * bv;
        b_sum_sq += bv * bv;
    }
    let norm_b = b_sum_sq.sqrt();
    if a_norm == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (a_norm * norm_b)
}
