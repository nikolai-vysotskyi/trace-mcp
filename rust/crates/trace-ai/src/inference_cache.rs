// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Content-addressable inference cache backed by SQLite.
//!
//! Mirrors `src/ai/inference-cache.ts`:
//! - legacy key: `sha256(model + "\0" + prompt)` hex;
//! - budgeted key (when `max_tokens` is set):
//!   `sha256(model + "\0" + max_tokens + "\0" + prompt)` hex — the output
//!   budget is part of the key because the response depends on it (GH#1423);
//! - `prompt_hash = sha256(prompt)` hex;
//! - rows live in `inference_cache` with `created_at = datetime('now')` and
//!   `ttl_days = 90`, expiring via
//!   `datetime(created_at, '+' || ttl_days || ' days') <= datetime('now')`.
//!
//! An omitted budget keeps the legacy key so budget-less callers still hit
//! pre-existing entries.

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{AiError, AiResult};

/// Compute the cache key for `(model, prompt, max_tokens)`.
pub fn cache_key(model: &str, prompt: &str, max_tokens: Option<u32>) -> String {
    let input = match max_tokens {
        None => format!("{model}\0{prompt}"),
        Some(max_tokens) => format!("{model}\0{max_tokens}\0{prompt}"),
    };
    sha256_hex(input.as_bytes())
}

/// `sha256(prompt)` hex, stored in `inference_cache.prompt_hash`.
pub fn prompt_hash(prompt: &str) -> String {
    sha256_hex(prompt.as_bytes())
}

fn sha256_hex(input: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// SQLite-backed inference cache over the `inference_cache` table.
pub struct InferenceCache<'a> {
    conn: &'a Connection,
}

impl<'a> InferenceCache<'a> {
    /// Wrap an existing connection (the v37 index schema already has the
    /// `inference_cache` table).
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    /// Fetch a non-expired cached response, or `None`.
    pub fn get(
        &self,
        model: &str,
        prompt: &str,
        max_tokens: Option<u32>,
    ) -> AiResult<Option<String>> {
        let key = cache_key(model, prompt, max_tokens);
        let row: Option<String> = self
            .conn
            .query_row(
                "SELECT response FROM inference_cache \
                 WHERE cache_key = ?1 \
                   AND datetime(created_at, '+' || ttl_days || ' days') > datetime('now')",
                [key],
                |row| row.get(0),
            )
            .optional()
            .map_err(AiError::from_sqlite)?;
        Ok(row)
    }

    /// Insert/replace a cached response with `ttl_days = 90`.
    pub fn set(
        &self,
        model: &str,
        prompt: &str,
        response: &str,
        max_tokens: Option<u32>,
    ) -> AiResult<()> {
        let key = cache_key(model, prompt, max_tokens);
        self.conn
            .execute(
                "INSERT OR REPLACE INTO inference_cache \
                 (cache_key, model, prompt_hash, response, created_at, ttl_days) \
                 VALUES (?1, ?2, ?3, ?4, datetime('now'), 90)",
                params![key, model, prompt_hash(prompt), response],
            )
            .map_err(AiError::from_sqlite)?;
        Ok(())
    }

    /// Delete one cache entry.
    pub fn delete(&self, model: &str, prompt: &str, max_tokens: Option<u32>) -> AiResult<()> {
        let key = cache_key(model, prompt, max_tokens);
        self.conn
            .execute("DELETE FROM inference_cache WHERE cache_key = ?1", [key])
            .map_err(AiError::from_sqlite)?;
        Ok(())
    }

    /// Remove every expired entry, returning the number deleted.
    pub fn evict_expired(&self) -> AiResult<usize> {
        let deleted = self
            .conn
            .execute(
                "DELETE FROM inference_cache \
                 WHERE datetime(created_at, '+' || ttl_days || ' days') <= datetime('now')",
                [],
            )
            .map_err(AiError::from_sqlite)?;
        Ok(deleted)
    }
}
