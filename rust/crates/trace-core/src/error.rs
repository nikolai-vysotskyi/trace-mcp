// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

use std::fmt::Display;

use thiserror::Error;

/// Unified error type for the Rust workspace.
///
/// The variants intentionally carry plain messages so the crate stays
/// dependency-light and cheap to construct on hot paths. Stable categories
/// live in [`TraceError::code`] (the machine-readable value MCP tool payloads
/// emit as `{ "error": { "code", "message" } }`); human-readable detail lives
/// in the `Display` impl.
///
/// Prefer the small constructor and context helpers below over manually
/// formatting messages: they keep the variant/category identical across call
/// sites and make it cheap to add operation, identifier or remediation context
/// (`with_context`) without changing the wire contract.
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

    /// Whether the error describes caller input or an unknown identifier
    /// (`not_found`, `invalid_input`, `unsupported`) rather than an
    /// infrastructure failure (`io_error`, `db_error`, `parse_error`).
    ///
    /// Tool dispatchers can use this to distinguish "fix the arguments" from
    /// "retry / inspect the index" responses.
    pub fn is_client_error(&self) -> bool {
        matches!(
            self,
            TraceError::NotFound(_) | TraceError::InvalidInput(_) | TraceError::Unsupported(_)
        )
    }

    /// True for [`TraceError::NotFound`] (a missing symbol/file/entry).
    pub fn is_not_found(&self) -> bool {
        matches!(self, TraceError::NotFound(_))
    }

    /// Convenience constructor for a missing entity/identifier.
    pub fn not_found(detail: impl Into<String>) -> Self {
        TraceError::NotFound(detail.into())
    }

    /// Convenience constructor for invalid caller input.
    pub fn invalid_input(detail: impl Into<String>) -> Self {
        TraceError::InvalidInput(detail.into())
    }

    /// Convenience constructor for an unsupported operation.
    pub fn unsupported(detail: impl Into<String>) -> Self {
        TraceError::Unsupported(detail.into())
    }

    /// Convenience constructor for a parse/serialization failure.
    pub fn parse(detail: impl Into<String>) -> Self {
        TraceError::Parse(detail.into())
    }

    /// Convenience constructor for database errors from any displayable error.
    pub fn db<E: Display>(err: E) -> Self {
        TraceError::Db(err.to_string())
    }

    /// Database error with the operation/entity that failed and the underlying
    /// driver message, e.g. `insertSymbol src/a.ts::f#function: UNIQUE ...`.
    pub fn db_context<E: Display>(context: impl Display, err: E) -> Self {
        TraceError::Db(format!("{context}: {err}"))
    }

    /// Prefix caller-supplied context to an existing error while preserving
    /// its category (and therefore [`TraceError::code`]).
    ///
    /// Use this to add the operation, entity or identifier to an error that
    /// originated deeper in the stack:
    ///
    /// ```
    /// use trace_core::TraceError;
    ///
    /// let err = TraceError::not_found("'foo' is not in the index")
    ///     .with_context("get_symbol 'foo'");
    /// assert_eq!(err.code(), "not_found");
    /// assert_eq!(
    ///     err.to_string(),
    ///     "not found: get_symbol 'foo': 'foo' is not in the index"
    /// );
    /// ```
    pub fn with_context(self, context: impl Display) -> Self {
        match self {
            TraceError::NotFound(msg) => TraceError::NotFound(format!("{context}: {msg}")),
            TraceError::InvalidInput(msg) => TraceError::InvalidInput(format!("{context}: {msg}")),
            TraceError::Unsupported(msg) => TraceError::Unsupported(format!("{context}: {msg}")),
            TraceError::Db(msg) => TraceError::Db(format!("{context}: {msg}")),
            TraceError::Parse(msg) => TraceError::Parse(format!("{context}: {msg}")),
            TraceError::Io(err) => {
                TraceError::Io(std::io::Error::new(err.kind(), format!("{context}: {err}")))
            }
        }
    }
}

/// Workspace result alias using [`TraceError`].
pub type Result<T> = std::result::Result<T, TraceError>;

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::*;

    #[test]
    fn codes_are_stable_and_cover_every_variant() {
        let cases: [(TraceError, &str, bool); 6] = [
            (
                TraceError::not_found("'x' is not in the index"),
                "not_found",
                true,
            ),
            (
                TraceError::invalid_input("path is required"),
                "invalid_input",
                true,
            ),
            (
                TraceError::unsupported("not ported yet"),
                "unsupported",
                true,
            ),
            (
                TraceError::Io(std::io::Error::new(ErrorKind::NotFound, "missing")),
                "io_error",
                false,
            ),
            (TraceError::db("no such table: files"), "db_error", false),
            (TraceError::parse("invalid JSON"), "parse_error", false),
        ];
        for (err, code, client_error) in cases {
            assert_eq!(err.code(), code, "{err:?}");
            assert_eq!(err.is_client_error(), client_error, "{err:?}");
            assert_eq!(err.is_not_found(), code == "not_found", "{err:?}");
        }
    }

    #[test]
    fn display_messages_keep_their_contract_prefixes() {
        assert_eq!(
            TraceError::not_found("'x' is not in the index").to_string(),
            "not found: 'x' is not in the index"
        );
        assert_eq!(
            TraceError::invalid_input("missing required argument: path").to_string(),
            "invalid input: missing required argument: path"
        );
        assert_eq!(
            TraceError::unsupported("not implemented").to_string(),
            "unsupported: not implemented"
        );
        assert_eq!(
            TraceError::Db("locked".into()).to_string(),
            "database error: locked"
        );
        assert_eq!(
            TraceError::parse("bad json").to_string(),
            "parse error: bad json"
        );
        assert_eq!(
            TraceError::Io(std::io::Error::new(ErrorKind::PermissionDenied, "denied")).to_string(),
            "io error: denied"
        );
    }

    #[test]
    fn db_helper_and_context_add_operation_and_entity() {
        let db = TraceError::db("UNIQUE constraint failed");
        assert_eq!(db.code(), "db_error");
        assert_eq!(db.to_string(), "database error: UNIQUE constraint failed");

        let contextual = TraceError::db_context("insertSymbol src/a.ts::f#function", "locked");
        assert_eq!(contextual.code(), "db_error");
        assert_eq!(
            contextual.to_string(),
            "database error: insertSymbol src/a.ts::f#function: locked"
        );
    }

    #[test]
    fn with_context_preserves_category_and_wraps_io_kind() {
        let err =
            TraceError::not_found("'foo' is not in the index").with_context("get_symbol 'foo'");
        assert_eq!(err.code(), "not_found");
        assert!(err.is_not_found());
        assert_eq!(
            err.to_string(),
            "not found: get_symbol 'foo': 'foo' is not in the index"
        );

        let io = TraceError::Io(std::io::Error::new(ErrorKind::PermissionDenied, "denied"))
            .with_context("read config.toml");
        assert_eq!(io.code(), "io_error");
        assert_eq!(io.to_string(), "io error: read config.toml: denied");
        match io {
            TraceError::Io(inner) => assert_eq!(inner.kind(), ErrorKind::PermissionDenied),
            other => panic!("expected io variant, got {other:?}"),
        }
    }
}
