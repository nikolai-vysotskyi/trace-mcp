use thiserror::Error;

/// Unified error type for the Rust workspace.
#[derive(Debug, Error)]
pub enum TraceError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Db(String),
    #[error("parse error: {0}")]
    Parse(String),
}

impl TraceError {
    /// Stable machine-readable error code used in MCP tool payloads.
    pub fn code(&self) -> &'static str {
        match self {
            TraceError::NotFound(_) => "not_found",
            TraceError::InvalidInput(_) => "invalid_input",
            TraceError::Unsupported(_) => "unsupported",
            TraceError::Io(_) => "io_error",
            TraceError::Db(_) => "db_error",
            TraceError::Parse(_) => "parse_error",
        }
    }

    /// Convenience constructor for database errors from any displayable error.
    pub fn db<E: std::fmt::Display>(err: E) -> Self {
        TraceError::Db(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, TraceError>;
