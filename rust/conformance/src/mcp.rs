// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Minimal MCP JSON-RPC client over a child process's newline-delimited stdio.
//! Used to drive both the Rust `trace serve --stdio` binary and the TypeScript
//! reference server identically.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::paths::wait_child_with_rusage;

use serde_json::Value;

/// A running MCP server reached over stdio.
pub struct McpServer {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<String>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<Vec<u8>>>,
    notifications: Vec<Value>,
    label: String,
    /// Set once `wait_child_with_rusage` (or a fallback wait) has reaped the
    /// child, so `Drop` never signals a potentially reused pid.
    reaped: bool,
}

/// Result of shutting a server down.
#[derive(Debug, Clone)]
pub struct ShutdownInfo {
    pub status: Option<ExitStatus>,
    pub timed_out: bool,
    pub stderr: String,
    pub notifications: Vec<Value>,
    /// Peak resident set size over the server process lifetime, from
    /// `wait4(2)`/`getrusage` `ru_maxrss` (bytes). `None` if unavailable.
    pub peak_rss_bytes: Option<u64>,
}

impl McpServer {
    /// Spawn the command (stdin/stdout/stderr piped) and start reader threads.
    pub fn spawn(mut command: Command, label: &str) -> Result<Self, String> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| format!("{label}: failed to spawn server: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("{label}: server stdin not piped"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{label}: server stdout not piped"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| format!("{label}: server stderr not piped"))?;

        let (tx, rx) = mpsc::channel::<String>();
        let stdout_thread = std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(line) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let stderr_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        });

        Ok(Self {
            child,
            stdin: Some(stdin),
            rx,
            stdout_thread: Some(stdout_thread),
            stderr_thread: Some(stderr_thread),
            notifications: Vec::new(),
            label: label.to_string(),
            reaped: false,
        })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.notifications)
    }

    /// Read pending server lines for up to `window` without requiring a
    /// response, collecting JSON-RPC notifications into `self.notifications`.
    pub fn collect_notifications(&mut self, window: Duration) {
        let deadline = Instant::now() + window;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.rx.recv_timeout(remaining) {
                Err(_) => break,
                Ok(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                        if value.get("id").is_none() && value.get("method").is_some() {
                            self.notifications.push(value);
                        }
                    }
                }
            }
        }
    }

    /// Remove and return a queued notification matching `method`, if any.
    pub fn take_notification(&mut self, method: &str) -> Option<Value> {
        let position = self.notifications.iter().position(|notification| {
            notification.get("method").and_then(Value::as_str) == Some(method)
        })?;
        Some(self.notifications.remove(position))
    }

    /// Write one already-serialized JSON line (no trailing newline required).
    pub fn write_raw(&mut self, raw: &str) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| format!("{}: stdin already closed", self.label))?;
        let compact = raw.trim();
        if compact.contains('\n') {
            return Err(format!(
                "{}: refusing to write multi-line JSON-RPC message",
                self.label
            ));
        }
        stdin
            .write_all(compact.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("{}: failed to write request: {e}", self.label))
    }

    pub fn send_message(&mut self, message: &Value) -> Result<(), String> {
        let raw = serde_json::to_string(message)
            .map_err(|e| format!("{}: failed to serialize request: {e}", self.label))?;
        self.write_raw(&raw)
    }

    /// Send a notification (no `id`) and do not wait for a response.
    pub fn notify(&mut self, method: &str, params: Option<Value>) -> Result<(), String> {
        let mut message = serde_json::json!({ "jsonrpc": "2.0", "method": method });
        if let Some(params) = params {
            message["params"] = params;
        }
        self.send_message(&message)
    }

    fn read_line(&mut self, timeout: Duration) -> Result<Option<Value>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "{}: timed out after {} ms waiting for a message",
                    self.label,
                    timeout.as_millis()
                ));
            }
            let line = match self.rx.recv_timeout(remaining) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!(
                        "{}: timed out after {} ms waiting for a message",
                        self.label,
                        timeout.as_millis()
                    ))
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(trimmed).map_err(|e| {
                format!(
                    "{}: invalid JSON from server ({e}): {}",
                    self.label,
                    preview(trimmed)
                )
            })?;
            return Ok(Some(value));
        }
    }

    /// Send a JSON-RPC request and wait for the response with the same `id`.
    /// Server notifications seen meanwhile are collected (not treated as errors).
    pub fn request(&mut self, message: &Value, timeout: Duration) -> Result<Value, String> {
        let expected_id = message
            .get("id")
            .cloned()
            .ok_or_else(|| format!("{}: request is missing `id`", self.label))?;
        self.send_message(message)?;
        self.await_response(&expected_id, timeout)
    }

    /// Wait for a response with `expected_id` after its request was written.
    pub fn await_response(
        &mut self,
        expected_id: &Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "{}: timed out after {} ms waiting for response id {}",
                    self.label,
                    timeout.as_millis(),
                    expected_id
                ));
            }
            let Some(message) = self.read_line(remaining)? else {
                return Err(format!(
                    "{}: server closed stdout before responding to id {}",
                    self.label, expected_id
                ));
            };
            if message.get("id") == Some(expected_id) {
                return Ok(message);
            }
            // Server-initiated notifications are asynchronous and allowed.
            if message.get("id").is_none() && message.get("method").is_some() {
                self.notifications.push(message);
                continue;
            }
            return Err(format!(
                "{}: unexpected message id {:?} while waiting for {}: {}",
                self.label,
                message.get("id"),
                expected_id,
                preview(&message.to_string())
            ));
        }
    }

    /// Verify that the server sends nothing for a notification within `window`.
    pub fn assert_silent(&mut self, window: Duration) -> Result<(), String> {
        let deadline = Instant::now() + window;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            match self.rx.recv_timeout(remaining) {
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    return Err(format!(
                        "{}: expected no response to notification, got {}",
                        self.label,
                        preview(trimmed)
                    ));
                }
            }
        }
    }

    /// Close stdin, wait for exit (killing on timeout), join readers and
    /// collect stderr + any notifications seen during the session.
    pub fn shutdown(&mut self, timeout: Duration) -> ShutdownInfo {
        self.stdin.take();
        let (status, timed_out, peak_rss_bytes) =
            match wait_child_with_rusage(&mut self.child, timeout) {
                Ok(wait) => {
                    self.reaped = true;
                    (wait.status, wait.timed_out, wait.peak_rss_bytes)
                }
                Err(_) => {
                    let _ = self.child.kill();
                    let status = self.child.wait().ok();
                    self.reaped = true;
                    (status, false, None)
                }
            };
        if let Some(handle) = self.stdout_thread.take() {
            let _ = handle.join();
        }
        while let Ok(line) = self.rx.try_recv() {
            if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
                if value.get("id").is_none() && value.get("method").is_some() {
                    self.notifications.push(value);
                }
            }
        }
        let stderr = self
            .stderr_thread
            .take()
            .and_then(|handle| handle.join().ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
            .unwrap_or_default();
        ShutdownInfo {
            status,
            timed_out,
            stderr,
            notifications: std::mem::take(&mut self.notifications),
            peak_rss_bytes,
        }
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.stdin.take();
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.reaped = true;
        }
        if let Some(handle) = self.stdout_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

fn preview(text: &str) -> String {
    if text.chars().count() <= 200 {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(200).collect();
        format!("{truncated}…")
    }
}
