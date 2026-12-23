// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Conformance harness for the trace-mcp Rust rewrite (WP-L).
//!
//! - [`replay`]: replay the recorded golden MCP wire traffic against the Rust
//!   `trace serve --stdio` binary and report matches/gaps/unsupported tools.
//! - [`differential`]: run the TypeScript reference server and the Rust binary
//!   on the same shared fixture repo and compare normalized responses.
//! - [`perf`]: cold/incremental indexing, query latency and RSS gates against
//!   TS baseline thresholds.
//! - [`daemon_diff`]: HTTP daemon REST/SSE contract differential gate against
//!   the captured TypeScript goldens.

pub mod daemon_diff;
pub mod differential;
pub mod mcp;
pub mod normalize;
pub mod paths;
pub mod perf;
pub mod replay;
pub mod response;
pub mod wire;
