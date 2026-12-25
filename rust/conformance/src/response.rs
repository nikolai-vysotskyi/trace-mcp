// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! JSON-RPC response inspection helpers shared by replay and differential.

use serde_json::{json, Value};

/// Parsed view of a JSON-RPC response envelope.
#[derive(Debug, Clone)]
pub struct ResponseOutcome {
    /// `success`, `tool_error`, or `protocol_error`.
    pub outcome: &'static str,
    /// Tool payload for `content[0].text` (parsed JSON when possible, otherwise
    /// a string), or the JSON-RPC `error` object for `protocol_error`.
    pub payload: Value,
    /// `error.code` for protocol errors.
    pub error_code: Option<i64>,
    /// Raw `content[0].text` for tool results.
    pub text: Option<String>,
}

/// Validate the JSON-RPC envelope (protocol version, matching id, result or
/// error present).
pub fn check_envelope(response: &Value, expected_id: Option<&Value>) -> Result<(), String> {
    let Some(object) = response.as_object() else {
        return Err(format!("response is not a JSON object: {response}"));
    };
    match object.get("jsonrpc").and_then(Value::as_str) {
        Some("2.0") => {}
        other => return Err(format!("response jsonrpc must be \"2.0\", got {other:?}")),
    }
    if let Some(expected_id) = expected_id {
        let actual_id = object.get("id");
        if actual_id != Some(expected_id) {
            return Err(format!(
                "response id mismatch: expected {expected_id}, got {:?}",
                actual_id
            ));
        }
    }
    if object.contains_key("result") {
        return Ok(());
    }
    if let Some(error) = object.get("error") {
        let has_code = error.get("code").and_then(Value::as_i64).is_some();
        let has_message = error.get("message").and_then(Value::as_str).is_some();
        if !has_code || !has_message {
            return Err(format!("malformed JSON-RPC error object: {error}"));
        }
        return Ok(());
    }
    Err("response has neither `result` nor `error`".to_string())
}

/// Parse a `tools/call` (or any JSON-RPC) response into an outcome.
pub fn analyze_response(response: &Value) -> Result<ResponseOutcome, String> {
    if let Some(result) = response.get("result") {
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|blocks| blocks.first())
            .and_then(|block| block.get("text"))
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        let payload = match &text {
            Some(text) => {
                serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.clone()))
            }
            None => result.clone(),
        };
        return Ok(ResponseOutcome {
            outcome: if is_error { "tool_error" } else { "success" },
            payload,
            error_code: None,
            text,
        });
    }
    if let Some(error) = response.get("error") {
        return Ok(ResponseOutcome {
            outcome: "protocol_error",
            payload: error.clone(),
            error_code: error.get("code").and_then(Value::as_i64),
            text: None,
        });
    }
    Err("response has neither `result` nor `error`".to_string())
}

/// True when a response is the JSON-RPC `-32602 Unknown tool` error.
pub fn is_unknown_tool_error(response: &Value) -> bool {
    response
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_i64)
        == Some(-32602)
        && response
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .map(|message| message.contains("Unknown tool"))
            .unwrap_or(false)
}

/// Extract a tool error payload's `error.code` string (if any).
pub fn payload_error_code(payload: &Value) -> Option<String> {
    payload
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str)
        .map(|code| code.to_string())
}

/// Remove per-exchange response hashes before baseline drift comparison.
/// Their inputs include wall-clock-derived scores (e.g. task-context recency),
/// so hashes legitimately change between runs; outcome/diff fields stay pinned.
pub fn strip_baseline_volatile(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("rust_sha256");
            for child in map.values_mut() {
                strip_baseline_volatile(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_baseline_volatile(item);
            }
        }
        _ => {}
    }
}

/// Wrap a `serverInfo` result for cross-version comparison, replacing its
/// `version` string with `<VERSION>`.
///
/// Recorded TS fixtures were captured at the reference release (3.48.1), while
/// the Rust binary reports the Cargo workspace version that release-please
/// bumps for each release. The actual Rust version is captured separately in
/// `report.rust_version` and asserted against `CARGO_PKG_VERSION`; every other
/// `serverInfo` field stays strict contract.
pub fn comparable_server_info(result: &Value) -> Value {
    let mut server_info = result.get("serverInfo").cloned().unwrap_or(Value::Null);
    if let Some(object) = server_info.as_object_mut() {
        if object.get("version").is_some_and(Value::is_string) {
            object.insert("version".into(), Value::String("<VERSION>".into()));
        }
    }
    json!({ "serverInfo": server_info })
}

/// Stable hash input combining outcome and payload.
pub fn outcome_hash_value(outcome: &str, payload: &Value) -> Value {
    serde_json::json!({ "outcome": outcome, "payload": payload })
}
