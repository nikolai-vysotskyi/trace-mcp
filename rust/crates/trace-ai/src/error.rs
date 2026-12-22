// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Error types for the feature-gated AI/embeddings layer.
//!
//! Messages mirror the TypeScript `DimensionMismatchError` /
//! `ProviderMismatchError` text so callers and logs stay comparable.

use thiserror::Error;

/// Unified error type for AI/embeddings operations.
#[derive(Debug, Error)]
pub enum AiError {
    /// Vector length did not match the stamped embedding dimensionality.
    #[error(
        "Vector dimension mismatch: expected {expected}, got {got}. \
         Run embed_repo with force=true to re-embed."
    )]
    DimensionMismatch { expected: usize, got: usize },

    /// The on-disk index was built with a different provider/model.
    #[error(
        "Embedding provider mismatch: index was built with {stored_provider}/{stored_model}, \
         current config uses {active_provider}/{active_model}. \
         Run embed_repo with force=true to re-embed under the new provider, \
         or revert the AI provider config to match the index."
    )]
    ProviderMismatch {
        stored_provider: String,
        stored_model: String,
        active_provider: String,
        active_model: String,
    },

    /// The embedding provider host refused/failed to answer (local server down).
    #[error("embedding host unreachable: {message}")]
    HostUnreachable { message: String },

    /// Insert into `symbol_embeddings` hit the `symbols(id)` foreign key
    /// because the symbol was deleted while the provider call was in flight.
    #[error("foreign key constraint failed: {0}")]
    ForeignKeyViolation(String),

    /// SQLite failure.
    #[error("database error: {0}")]
    Db(String),

    /// Provider/backend failure (HTTP, ONNX pipeline, sidecar, …).
    #[error("embedding backend error: {0}")]
    Backend(String),

    /// Filesystem/process failure.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// Malformed caller input.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Feature intentionally not implemented in the Rust foundation yet.
    #[error("unsupported: {0}")]
    Unsupported(String),
}

/// Convenience result alias for the AI layer.
pub type AiResult<T> = std::result::Result<T, AiError>;

impl AiError {
    /// Construct a [`AiError::HostUnreachable`].
    pub fn host_unreachable(message: impl Into<String>) -> Self {
        Self::HostUnreachable {
            message: message.into(),
        }
    }

    /// Construct a [`AiError::Backend`].
    pub fn backend(message: impl Into<String>) -> Self {
        Self::Backend(message.into())
    }

    /// Map a `rusqlite::Error`, preserving the FK-violation classification used
    /// by the embedding batch loop to skip symbols deleted mid-flight.
    pub fn from_sqlite(err: rusqlite::Error) -> Self {
        let is_fk = match &err {
            rusqlite::Error::SqliteFailure(inner, msg) => {
                inner.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
                    || msg
                        .as_deref()
                        .is_some_and(|m| m.contains("FOREIGN KEY constraint failed"))
            }
            _ => false,
        };
        if is_fk {
            let detail = match &err {
                rusqlite::Error::SqliteFailure(_, msg) => {
                    msg.clone().unwrap_or_else(|| err.to_string())
                }
                _ => err.to_string(),
            };
            return Self::ForeignKeyViolation(detail);
        }
        Self::Db(err.to_string())
    }

    /// True when the failure is a dead/unreachable provider host.
    pub fn is_host_unreachable(&self) -> bool {
        matches!(self, Self::HostUnreachable { .. })
    }

    /// True when the failure is a vector dimensionality mismatch.
    pub fn is_dimension_mismatch(&self) -> bool {
        matches!(self, Self::DimensionMismatch { .. })
    }

    /// True when the failure is a SQLite foreign-key violation.
    pub fn is_foreign_key_violation(&self) -> bool {
        matches!(self, Self::ForeignKeyViolation(_))
    }
}

impl From<rusqlite::Error> for AiError {
    fn from(err: rusqlite::Error) -> Self {
        Self::from_sqlite(err)
    }
}
