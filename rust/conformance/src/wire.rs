// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Parser for the recorded golden MCP wire JSONL fixture
//! (`golden-mcp-wire.jsonl`, schema `trace-mcp.golden-wire.v1`).

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const WIRE_SCHEMA: &str = "trace-mcp.golden-wire.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireRecord {
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub timing_ms: Option<f64>,
    #[serde(default)]
    pub request: Option<WireRequest>,
    #[serde(default)]
    pub response: Option<WireResponse>,
    #[serde(default)]
    pub response_http: Option<Value>,
    #[serde(default)]
    pub parsed: Option<Value>,
    #[serde(default)]
    pub after_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireRequest {
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub raw: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireResponse {
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub raw: Option<String>,
    #[serde(default)]
    pub transport: Option<Value>,
}

impl WireRecord {
    /// Parsed golden JSON-RPC response, when this record is a request/response.
    pub fn golden_response(&self) -> Result<Option<Value>, String> {
        let Some(response) = &self.response else {
            return Ok(None);
        };
        let Some(raw) = &response.raw else {
            return Ok(None);
        };
        serde_json::from_str(raw)
            .map(Some)
            .map_err(|e| format!("invalid golden response raw for seq {}: {e}", self.seq))
    }

    /// JSON-RPC request body to replay (prefers the captured `raw`).
    pub fn request_value(&self) -> Result<Option<Value>, String> {
        let Some(request) = &self.request else {
            return Ok(None);
        };
        if let Some(raw) = &request.raw {
            return serde_json::from_str(raw)
                .map(Some)
                .map_err(|e| format!("invalid golden request raw for seq {}: {e}", self.seq));
        }
        let Some(method) = &request.method else {
            return Ok(None);
        };
        let mut value = serde_json::json!({ "jsonrpc": "2.0", "method": method });
        if let Some(id) = &request.id {
            value["id"] = id.clone();
        }
        if let Some(params) = &request.params {
            value["params"] = params.clone();
        }
        Ok(Some(value))
    }
}

/// A session and its records in file order.
#[derive(Debug, Clone)]
pub struct WireSession {
    pub name: String,
    pub transport: String,
    pub preset: String,
    pub records: Vec<WireRecord>,
}

/// Load the JSONL wire fixture, validating the schema tag when present.
pub fn load_wire(path: &Path) -> Result<Vec<WireRecord>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read golden wire fixture {}: {e}", path.display()))?;
    let mut records = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let record: WireRecord = serde_json::from_str(trimmed)
            .map_err(|e| format!("invalid JSON in {} line {}: {e}", path.display(), index + 1))?;
        if let Some(schema) = &record.schema {
            if schema != WIRE_SCHEMA {
                return Err(format!(
                    "unexpected wire schema {schema:?} in {} line {}",
                    path.display(),
                    index + 1
                ));
            }
        }
        records.push(record);
    }
    Ok(records)
}

/// Group records into sessions, preserving first-seen session order.
pub fn group_sessions(records: &[WireRecord]) -> Vec<WireSession> {
    let mut sessions: Vec<WireSession> = Vec::new();
    for record in records {
        if let Some(existing) = sessions.iter_mut().find(|s| s.name == record.session) {
            existing.records.push(record.clone());
            continue;
        }
        sessions.push(WireSession {
            name: record.session.clone(),
            transport: record.transport.clone(),
            preset: record.preset.clone(),
            records: vec![record.clone()],
        });
    }
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_record_without_optional_fields() {
        let line = r#"{"session":"s","transport":"stdio","preset":"standard","seq":2,"kind":"client_notification","request":{"method":"notifications/initialized","id":null,"params":{},"raw":"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}"}}"#;
        let record: WireRecord = serde_json::from_str(line).unwrap();
        assert_eq!(record.kind, "client_notification");
        assert!(record.response.is_none());
        let request = record.request_value().unwrap().unwrap();
        assert_eq!(request["method"], "notifications/initialized");
        assert!(request.get("id").is_none());
    }

    #[test]
    fn groups_sessions_in_first_seen_order() {
        let records: Vec<WireRecord> = ["b", "a", "b"]
            .iter()
            .enumerate()
            .map(|(i, name)| WireRecord {
                schema: None,
                session: name.to_string(),
                transport: "stdio".into(),
                preset: "standard".into(),
                seq: i as u64,
                kind: "request_response".into(),
                timing_ms: None,
                request: None,
                response: None,
                response_http: None,
                parsed: None,
                after_seq: None,
            })
            .collect();
        let sessions = group_sessions(&records);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].name, "b");
        assert_eq!(sessions[0].records.len(), 2);
        assert_eq!(sessions[1].name, "a");
    }
}
