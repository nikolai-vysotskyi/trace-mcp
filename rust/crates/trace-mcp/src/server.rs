// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP JSON-RPC server over stdio (newline-delimited JSON messages) plus the
//! transport-agnostic message handler used by tests and future HTTP daemon.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::protocol::{
    error, error_codes, negotiated_protocol_version, server_instructions, success, JsonRpcMessage,
    SERVER_DESCRIPTION, SERVER_NAME, SERVER_TITLE, SERVER_VERSION, SERVER_WEBSITE_URL,
};
use crate::tools::{ToolContext, ToolRegistry};

/// MCP server bound to one project root + SQLite store.
pub struct Server {
    registry: ToolRegistry,
    ctx: ToolContext,
}

impl Server {
    /// Open the project DB at `db_path` and build the built-in tool surface.
    pub fn new(project_root: impl AsRef<Path>, db_path: impl AsRef<Path>) -> Result<Self> {
        let store = Store::open(db_path.as_ref())?;
        Ok(Self {
            registry: ToolRegistry::with_builtin(),
            ctx: ToolContext::new(project_root.as_ref().to_path_buf(), store),
        })
    }

    /// Build a server around an existing store (tests, embedded use).
    pub fn with_store(project_root: impl Into<PathBuf>, store: Store) -> Self {
        Self {
            registry: ToolRegistry::with_builtin(),
            ctx: ToolContext::new(project_root, store),
        }
    }

    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    pub fn registry_mut(&mut self) -> &mut ToolRegistry {
        &mut self.registry
    }

    pub fn context(&self) -> &ToolContext {
        &self.ctx
    }

    /// Invoke a tool directly (CLI helpers, tests). Maps unknown tool to
    /// `InvalidInput`.
    pub fn call_tool(&self, name: &str, args: Value) -> Result<Value> {
        self.registry.call(&self.ctx, name, &args)
    }

    /// Handle one decoded JSON-RPC message. Returns:
    /// - `Some(response)` for requests,
    /// - `None` for notifications / messages that must not be answered.
    pub fn handle_message(&self, message: &Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let Some(id) = id else {
            // Notification (e.g. notifications/initialized) — never answered.
            return None;
        };

        let parsed: JsonRpcMessage = match serde_json::from_value(message.clone()) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Some(error(
                    id,
                    error_codes::INVALID_REQUEST,
                    "Invalid Request",
                    Some(json!({ "detail": err.to_string() })),
                ));
            }
        };

        let Some(method) = parsed.method.as_deref() else {
            return Some(error(
                id,
                error_codes::INVALID_REQUEST,
                "Invalid Request: missing method",
                None,
            ));
        };
        let params = parsed.params.unwrap_or(Value::Null);

        let response = match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str);
                let version = negotiated_protocol_version(requested);
                Some(success(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {
                            "tools": { "listChanged": false },
                            "resources": { "listChanged": false },
                        },
                        "serverInfo": {
                            "name": SERVER_NAME,
                            "title": SERVER_TITLE,
                            "description": SERVER_DESCRIPTION,
                            "websiteUrl": SERVER_WEBSITE_URL,
                            "version": SERVER_VERSION,
                        },
                        "instructions": server_instructions(),
                    }),
                ))
            }
            "ping" => Some(success(id, json!({}))),
            "tools/list" => Some(success(id, self.registry.tools_list())),
            "tools/call" => Some(self.handle_tools_call(id, &params)),
            "resources/list" => Some(success(id, json!({ "resources": [] }))),
            "resources/templates/list" => Some(success(id, json!({ "resourceTemplates": [] }))),
            "prompts/list" => Some(success(id, json!({ "prompts": [] }))),
            other => Some(error(
                id,
                error_codes::METHOD_NOT_FOUND,
                &format!("Method not found: {other}"),
                None,
            )),
        };
        response
    }

    fn handle_tools_call(&self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                "Invalid params: `name` is required",
                None,
            );
        };
        if self.registry.get(name).is_none() {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                &format!("Unknown tool: {name}"),
                Some(json!({ "available": self.registry.names() })),
            );
        }
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        match self.registry.call(&self.ctx, name, &args) {
            Ok(payload) => {
                let text = serde_json::to_string(&payload).unwrap_or_else(|e| {
                    json!({ "error": { "code": "serialize_error", "message": e.to_string() } })
                        .to_string()
                });
                success(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false,
                    }),
                )
            }
            Err(err) => {
                let payload = json!({
                    "error": {
                        "code": err.code(),
                        "message": err.to_string(),
                    }
                });
                success(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": payload.to_string() }],
                        "isError": true,
                    }),
                )
            }
        }
    }

    /// Parse a raw JSON line and produce the response line (without trailing
    /// newline), or `None` for notifications.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let message: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(err) => {
                let response = error(
                    Value::Null,
                    error_codes::PARSE_ERROR,
                    "Parse error",
                    Some(json!({ "detail": err.to_string() })),
                );
                return Some(response.to_string());
            }
        };
        // JSON-RPC batch: MCP stdio does not use batches, but answer arrays
        // with an empty response list rather than mis-parsing them.
        if !message.is_object() {
            let response = error(
                Value::Null,
                error_codes::INVALID_REQUEST,
                "Invalid Request: expected a JSON object",
                None,
            );
            return Some(response.to_string());
        }
        self.handle_message(&message).map(|v| v.to_string())
    }

    /// Serve newline-delimited JSON-RPC over stdin/stdout until EOF.
    pub fn serve_stdio(&self) -> Result<()> {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        let mut reader = stdin.lock();
        let mut writer = stdout.lock();
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            if let Some(response) = self.handle_line(&line) {
                writer.write_all(response.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

/// Convenience: parse a JSON line into a `Value` or a `TraceError`.
pub fn parse_json_line(line: &str) -> Result<Value> {
    serde_json::from_str(line.trim())
        .map_err(|e| TraceError::InvalidInput(format!("invalid JSON: {e}")))
}
