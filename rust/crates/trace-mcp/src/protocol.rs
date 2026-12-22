// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Minimal MCP JSON-RPC 2.0 protocol constants and envelope helpers.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const JSONRPC_VERSION: &str = "2.0";
/// Newest MCP protocol revision this scaffold speaks.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
/// Protocol revisions accepted from clients in `initialize` (echoed back).
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

pub const SERVER_NAME: &str = "trace";
pub const SERVER_TITLE: &str = "Trace — Code Intelligence";
pub const SERVER_WEBSITE_URL: &str = "https://trace-mcp.com";
pub const SERVER_DESCRIPTION: &str = "Precomputed code graph for AI agents: symbol search, file outlines, call graphs, and change-impact analysis, served instead of raw file reads. Not a distributed-tracing or logging server.";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// JSON-RPC error codes used by the server.
pub mod error_codes {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
}

/// Incoming JSON-RPC message (request or notification).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JsonRpcMessage {
    #[serde(default)]
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
}

impl JsonRpcMessage {
    /// True when the message expects a response.
    pub fn is_request(&self) -> bool {
        self.id.is_some()
    }
}

/// Build a successful JSON-RPC response.
pub fn success(id: Value, result: Value) -> Value {
    let mut response = Map::with_capacity(3);
    response.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.to_string()));
    response.insert("id".into(), id);
    response.insert("result".into(), result);
    Value::Object(response)
}

/// Build a JSON-RPC error response.
pub fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut err = Map::with_capacity(if data.is_some() { 3 } else { 2 });
    err.insert("code".into(), Value::Number(code.into()));
    err.insert("message".into(), Value::String(message.to_string()));
    if let Some(data) = data {
        err.insert("data".into(), data);
    }
    let mut response = Map::with_capacity(3);
    response.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.to_string()));
    response.insert("id".into(), id);
    response.insert("error".into(), Value::Object(err));
    Value::Object(response)
}

/// Choose the protocol version to answer `initialize` with.
pub fn negotiated_protocol_version(requested: Option<&str>) -> String {
    match requested {
        Some(version) if SUPPORTED_PROTOCOL_VERSIONS.contains(&version) => version.to_string(),
        _ => LATEST_PROTOCOL_VERSION.to_string(),
    }
}

/// Default `instructions` string returned by `initialize`.
pub fn server_instructions() -> String {
    "trace-mcp (Rust scaffold): precomputed code graph MCP server. Use get_outline for a file's symbols, \
     get_symbol for one symbol's source, and search for symbol lookup instead of raw file reads. \
     Lexical search only in this scaffold; AI/semantic tools are not present yet."
        .to_string()
}
