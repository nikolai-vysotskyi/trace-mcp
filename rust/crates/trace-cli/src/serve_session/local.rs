// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! In-process fallback backend: a `trace_mcp::Server` answering the client
//! directly. Mirrors TS `LocalBackend` at the message boundary — `send`
//! returns the response frame plus any server-initiated notifications.

use std::path::Path;

use serde_json::Value;
use trace_mcp::{Server, ServerOptions};

pub struct LocalBackend {
    server: Server,
}

impl LocalBackend {
    pub fn new(
        project_root: &Path,
        db_path: &Path,
        options: ServerOptions,
    ) -> trace_core::Result<Self> {
        let server = Server::with_options(project_root, db_path, options)?;
        Ok(Self { server })
    }

    /// Handle one client frame, returning outgoing frames in order (response
    /// first, then queued notifications if any).
    pub fn send(&self, message: &Value) -> Vec<Value> {
        let mut frames = Vec::new();
        if let Some(response) = self.server.handle_message(message) {
            frames.push(response);
        }
        frames.extend(self.server.take_notifications());
        frames
    }
}
