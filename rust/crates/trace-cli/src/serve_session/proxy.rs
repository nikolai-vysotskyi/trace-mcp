// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon proxy backend mirroring TS `src/daemon/router/proxy-backend.ts`.
//!
//! The daemon serves one full surface to every session; the client's preset is
//! applied here, at the session boundary: `tools/list` responses are filtered,
//! preset-deferred `tools/call`s are rejected without forwarding, `load_tools`
//! and `get_preset_info` are answered locally from the daemon's advertised
//! surface, and `tools.exclude` blocks `batch` dispatch of excluded names.
//!
//! All requests are synchronous loopback POSTs to `/mcp` (the Rust stdio loop
//! handles one client frame at a time, so there are no in-flight requests to
//! drain). A stale daemon session (`404 Session not found` /
//! `Session expired, reinitialize required`) is repaired transparently by
//! replaying the cached `initialize` frame and swallowing its response.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::client::{self, HttpError, Readiness, Response};
use super::filter::{available_presets, method_not_found, tool_text_response, ToolFilter};
use crate::commands::paths::Paths;
use crate::commands::{project_root, registry};

/// Max wall-clock to wait for the daemon's initialize reply during recovery.
const REINIT_TIMEOUT_MS: u64 = 10_000;
/// Max wall-clock for the internal `tools/list` that primes the deferred catalog.
const PRIME_TIMEOUT_MS: u64 = 5_000;
/// Id prefix for internal prime requests (matched by prefix so a late reply is
/// still swallowed instead of reaching the client).
const PRIME_ID_PREFIX: &str = "__trace_prime_tools_list_";
/// Reinitialize + retry attempts on a lost session before giving up.
const MAX_REINIT_ATTEMPTS: u32 = 2;
/// Budget for the best-effort project/client registration POSTs.
const REGISTER_TIMEOUT_MS: u64 = 1_000;
/// Timeout for ordinary tool-call POSTs (long indexing calls are legitimate).
const REQUEST_TIMEOUT_MS: u64 = 120_000;
/// Transient send retry budget (mirrors TS `withRetry`).
const MAX_SEND_ATTEMPTS: u32 = 3;
const INITIAL_RETRY_DELAY_MS: u64 = 200;
const MAX_RETRY_DELAY_MS: u64 = 800;

const PROXY_ABSOLUTE_MAX_MS: u64 = 120_000;
const WARMUP_PROGRESS_SLICE_MS: u64 = 2_000;
const LOAD_RTT_FACTOR: u64 = 4;
const MAX_LOAD_EXTRA_MS: u64 = 9_000;

#[derive(Debug)]
pub struct SendError {
    pub message: String,
}

impl SendError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

pub struct ProxyOptions {
    pub port: u16,
    pub paths: Paths,
    /// Project root the stdio session was started for (CLI `--root` / cwd).
    pub requested_root: String,
    /// Stable id for this stdio session (used for `/api/clients`).
    pub client_id: String,
    /// Preset name this session reports (`get_preset_info`, `?preset=`).
    pub preset_name: String,
    pub filter: Arc<ToolFilter>,
    /// Cached client `initialize` frame when this backend is created by a swap.
    pub initialize_frame: Option<Value>,
    pub init_timeout_ms: u64,
    pub warmup_grace_ms: u64,
}

#[derive(Debug, Clone)]
struct ToolSummary {
    name: String,
    description: Option<String>,
    input_schema: Option<Value>,
}

enum AttemptError {
    Transport(HttpError),
    SessionLost(String),
    Http { status: u16, body: String },
    Protocol(String),
}

impl AttemptError {
    fn is_transient(&self) -> bool {
        match self {
            AttemptError::Transport(_) => true,
            AttemptError::Http { status, .. } => matches!(status, 429 | 500 | 502 | 503 | 504),
            _ => false,
        }
    }

    fn message(&self) -> String {
        match self {
            AttemptError::Transport(err) => format!("transport error: {err}"),
            AttemptError::SessionLost(body) => {
                format!("daemon session lost: {}", body.trim())
            }
            AttemptError::Http { status, body } => format!("HTTP {status}: {}", body.trim()),
            AttemptError::Protocol(message) => message.clone(),
        }
    }
}

pub struct ProxyBackend {
    port: u16,
    paths: Paths,
    requested_root: String,
    project_root: String,
    worktree_hint: Option<String>,
    client_id: String,
    preset_name: String,
    filter: Arc<ToolFilter>,
    initialize_frame: Option<Value>,
    session_id: Option<String>,
    /// Names from the daemon's advertised surface; descriptions/schemas are
    /// fetched only when `load_tools` echoes them, never retained per session.
    daemon_tool_names: Vec<String>,
    prime_seq: u64,
    init_timeout_ms: u64,
    warmup_grace_ms: u64,
}

impl ProxyBackend {
    pub fn new(opts: ProxyOptions) -> Self {
        let initialize_frame = opts.initialize_frame.filter(is_initialize_request);
        Self {
            port: opts.port,
            paths: opts.paths,
            requested_root: opts.requested_root,
            project_root: String::new(),
            worktree_hint: None,
            client_id: opts.client_id,
            preset_name: opts.preset_name,
            filter: opts.filter,
            initialize_frame,
            session_id: None,
            daemon_tool_names: Vec::new(),
            prime_seq: 0,
            init_timeout_ms: opts.init_timeout_ms,
            warmup_grace_ms: opts.warmup_grace_ms,
        }
    }

    /// Resolve the project this session binds to and register with the daemon
    /// (best-effort project + client announcement, mirroring TS `start()`).
    pub fn start(&mut self) -> Result<(), SendError> {
        let target = resolve_proxy_project_root(&self.paths, &self.requested_root);
        self.project_root = target.root;
        self.worktree_hint = target.worktree_hint;
        self.register_with_daemon();
        Ok(())
    }

    /// Best-effort MCP session termination + client unregister (mirrors TS
    /// `stop()`, plus the daemon `DELETE /mcp` cleanup so the daemon drops its
    /// per-session state immediately instead of waiting for stale expiry).
    pub fn stop(&self) {
        if let Some(session_id) = &self.session_id {
            let headers = self.mcp_headers(Some(session_id));
            let _ = client::request(
                self.port,
                "DELETE",
                &self.mcp_path(),
                &headers,
                None,
                Duration::from_millis(REGISTER_TIMEOUT_MS),
            );
        }
        let path = format!("/api/clients?id={}", client::url_encode(&self.client_id));
        let auth = self.auth_headers();
        let _ = client::request(
            self.port,
            "DELETE",
            &path,
            &auth,
            None,
            Duration::from_millis(REGISTER_TIMEOUT_MS),
        );
    }

    /// Send one client frame through the proxy. `Ok(frames)` are the frames to
    /// write to stdout (empty for notifications / accepted 202s).
    pub fn send(&mut self, msg: &Value) -> Result<Vec<Value>, SendError> {
        if is_initialize_request(msg) {
            self.initialize_frame = Some(msg.clone());
        }

        // Local interception / preset gate, before anything reaches the daemon.
        let id = message_id(msg);
        if let Some(called) = tool_call_name(msg) {
            if called == "load_tools" {
                if let Some(id) = id.as_ref() {
                    return Ok(self.handle_load_tools(msg, id));
                }
            }
            if called == "get_preset_info" {
                if let Some(id) = id.as_ref() {
                    if let Some(frames) = self.handle_preset_info(id) {
                        return Ok(frames);
                    }
                }
            }
            if called == "batch" {
                if let Some(excluded) = self.excluded_batch_call(msg) {
                    return Ok(match id.as_ref() {
                        Some(id) => vec![method_not_found(
                            id,
                            &format!(
                                "Tool \"{excluded}\" is excluded by config and cannot be called through batch."
                            ),
                        )],
                        None => Vec::new(),
                    });
                }
            }
            if !self.filter.allowed(called) {
                return Ok(match id.as_ref() {
                    Some(id) => vec![method_not_found(
                        id,
                        &format!(
                            "Tool \"{called}\" is not available in this session's tool preset."
                        ),
                    )],
                    None => Vec::new(),
                });
            }
        }

        let list_request = message_method(msg) == Some("tools/list") && id.is_some();

        if is_initialize_request(msg) {
            return self.send_initialize(msg);
        }

        // Some MCP clients (e.g. Codex rmcp) send discovery/probe frames before
        // `initialize`. Forwarding them with no `mcp-session-id` guarantees a
        // 404 "Session expired, reinitialize required" from the daemon, which
        // would falsely count toward proxy-mode circuit-breaking.
        if self.session_id.is_none() && self.initialize_frame.is_none() {
            return Ok(pre_initialize_response(msg));
        }

        let session_id = self.session_id.clone();
        match self.post_mcp(msg, session_id.as_deref(), REQUEST_TIMEOUT_MS) {
            Ok(outcome) => Ok(self.shape_response(outcome, list_request)),
            Err(err) => {
                let can_reinit = matches!(err, AttemptError::SessionLost(_))
                    && self.initialize_frame.is_some()
                    && !is_initialize_request(msg);
                if !can_reinit {
                    return Err(SendError::new(err.message()));
                }
                let mut last = err;
                for _attempt in 1..=MAX_REINIT_ATTEMPTS {
                    match self.reestablish_session() {
                        Ok(()) => {
                            let sid = self.session_id.clone();
                            match self.post_mcp_no_retry(msg, sid.as_deref(), REQUEST_TIMEOUT_MS) {
                                Ok(outcome) => {
                                    return Ok(self.shape_response(outcome, list_request))
                                }
                                Err(retry_err) => {
                                    if matches!(retry_err, AttemptError::SessionLost(_)) {
                                        last = retry_err;
                                        continue;
                                    }
                                    return Err(SendError::new(retry_err.message()));
                                }
                            }
                        }
                        Err(reinit_err) => {
                            if matches!(reinit_err, AttemptError::SessionLost(_)) {
                                last = reinit_err;
                                continue;
                            }
                            return Err(SendError::new(reinit_err.message()));
                        }
                    }
                }
                Err(SendError::new(last.message()))
            }
        }
    }

    // ── Initialize / recovery ───────────────────────────────────────────

    fn send_initialize(&mut self, msg: &Value) -> Result<Vec<Value>, SendError> {
        let body = serde_json::to_vec(msg)
            .map_err(|err| SendError::new(format!("serialize initialize: {err}")))?;
        let headers = self.mcp_headers(None);
        let path = self.mcp_path();
        let mut attempt = 0u32;
        let res = loop {
            attempt += 1;
            match post_initialize_adaptive(
                self.port,
                &path,
                &headers,
                &body,
                self.init_timeout_ms,
                self.warmup_grace_ms,
            ) {
                Ok(res) => {
                    // Transient HTTP statuses get the same retry budget as
                    // transport blips (`isTransientError` covers 429 / 5xx).
                    let transient = matches!(res.status, 429 | 500 | 502 | 503 | 504);
                    if transient && attempt < MAX_SEND_ATTEMPTS {
                        let delay_ms =
                            (INITIAL_RETRY_DELAY_MS << (attempt - 1)).min(MAX_RETRY_DELAY_MS);
                        std::thread::sleep(Duration::from_millis(delay_ms));
                        continue;
                    }
                    break res;
                }
                Err(err) => {
                    // Retry a dropped connection the way `withRetry` does, but
                    // never past a watchdog timeout — that already spent the
                    // handshake budget and must fall back to local mode.
                    if attempt < MAX_SEND_ATTEMPTS && matches!(err, HttpError::Io(_)) {
                        let delay_ms =
                            (INITIAL_RETRY_DELAY_MS << (attempt - 1)).min(MAX_RETRY_DELAY_MS);
                        std::thread::sleep(Duration::from_millis(delay_ms));
                        continue;
                    }
                    return Err(SendError::new(format!("Daemon initialize failed: {err}")));
                }
            }
        };
        self.session_id = res.header("mcp-session-id").map(str::to_string);
        let outcome = interpret_mcp_response(res).map_err(|err| {
            SendError::new(format!("Daemon initialize failed: {}", err.message()))
        })?;
        if let Some(value) = &outcome {
            if value.get("error").is_some() {
                // A daemon that fails the handshake fast gets the same answer
                // as one that ignores it: replay the handshake locally.
                return Err(SendError::new(format!("Daemon initialize failed: {value}")));
            }
        }
        Ok(self.shape_response(outcome, false))
    }

    fn reestablish_session(&mut self) -> Result<(), AttemptError> {
        self.register_with_daemon();
        let init = self.initialize_frame.clone().ok_or_else(|| {
            AttemptError::Protocol("no cached initialize frame for recovery".to_string())
        })?;
        let res = self.post_raw(&init, None, REINIT_TIMEOUT_MS)?;
        let new_session_id = res.header("mcp-session-id").map(str::to_string);
        let outcome = interpret_mcp_response(res)?;
        if let Some(value) = outcome {
            if value.get("error").is_some() {
                return Err(AttemptError::Protocol(
                    "daemon initialize failed during session recovery".to_string(),
                ));
            }
        }
        let session_id = new_session_id.ok_or_else(|| {
            AttemptError::Protocol(
                "daemon did not return a session id during session recovery".to_string(),
            )
        })?;
        self.session_id = Some(session_id.clone());
        let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.post_mcp_no_retry(&initialized, Some(&session_id), REINIT_TIMEOUT_MS)?;
        eprintln!("trace-mcp (rust) proxy: session reestablished after daemon restart");
        Ok(())
    }

    // ── Local tool-surface handling ─────────────────────────────────────

    /// Answer `get_preset_info` from this session's own filter. `None` falls
    /// through to the normal (filtered) forwarding path.
    fn handle_preset_info(&mut self, id: &Value) -> Option<Vec<Value>> {
        if !self.filter.allowed("get_preset_info") || self.preset_name.is_empty() {
            return None;
        }
        self.ensure_daemon_tool_names();
        if self.daemon_tool_names.is_empty() {
            return None;
        }
        let filter = Arc::clone(&self.filter);
        let tool_names: Vec<&String> = self
            .daemon_tool_names
            .iter()
            .filter(|name| filter.allowed(name))
            .collect();
        let deferred: Vec<&String> = self
            .daemon_tool_names
            .iter()
            .filter(|name| !filter.allowed(name))
            .collect();
        let payload = json!({
            "active_preset": self.preset_name,
            "registered_tools": tool_names.len(),
            "tool_names": tool_names,
            "available_presets": available_presets(),
            "deferred_tools": deferred,
        });
        Some(vec![tool_text_response(id, &payload)])
    }

    /// Answer `load_tools` locally, widening this session's filter and pushing
    /// `notifications/tools/list_changed` (mirrors TS `handleLoadTools`).
    fn handle_load_tools(&mut self, msg: &Value, id: &Value) -> Vec<Value> {
        self.ensure_daemon_tool_names();
        let filter = Arc::clone(&self.filter);
        let deferred_names: Vec<String> = self
            .daemon_tool_names
            .iter()
            .filter(|name| !filter.allowed(name))
            .cloned()
            .collect();
        let known: HashSet<String> = self.daemon_tool_names.iter().cloned().collect();

        let args = msg.get("params").and_then(|params| params.get("arguments"));
        let preset = args
            .and_then(|args| args.get("preset"))
            .and_then(Value::as_str)
            .filter(|preset| !preset.is_empty())
            .map(str::to_string);
        let tools: Vec<String> = args
            .and_then(|args| args.get("tools"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        // No arguments is the discovery call (mirrors the in-process tool).
        if preset.is_none() && tools.is_empty() {
            let payload = json!({
                "loaded": [],
                "deferred_tools": deferred_names,
                "hint": trace_mcp::presets::DISCOVERY_HINT,
            });
            return vec![tool_text_response(id, &payload)];
        }

        let names =
            trace_mcp::presets::expand_load_request(preset.as_deref(), &tools, &deferred_names);
        let plan = trace_mcp::presets::plan_tool_load(
            &names,
            |name| known.contains(name) && filter.allowed(name),
            |name| known.contains(name),
            |name| filter.is_excluded(name),
        );

        let mut frames = Vec::new();
        if !plan.load.is_empty() {
            filter.load(&plan.load);
            frames.push(json!({
                "jsonrpc": "2.0",
                "method": "notifications/tools/list_changed",
            }));
        }

        // Echo schemas/descriptions only for tools loaded right now; never keep
        // the daemon's full schema catalog resident for the session lifetime.
        let by_name = self.fetch_tool_summaries(&plan.load);
        let tools_reply: Vec<Value> = plan
            .load
            .iter()
            .map(|name| {
                let mut entry = Map::new();
                entry.insert("name".to_string(), Value::String(name.clone()));
                if let Some(summary) = by_name.get(name.as_str()) {
                    if let Some(description) = &summary.description {
                        entry.insert(
                            "description".to_string(),
                            Value::String(description.clone()),
                        );
                    }
                    if let Some(schema) = &summary.input_schema {
                        entry.insert("input_schema".to_string(), schema.clone());
                    }
                }
                Value::Object(entry)
            })
            .collect();
        let still_deferred = deferred_names.len().saturating_sub(plan.load.len());

        let mut payload = Map::new();
        payload.insert("loaded".to_string(), json!(plan.load));
        payload.insert("already_loaded".to_string(), json!(plan.already_loaded));
        payload.insert("unknown".to_string(), json!(plan.unknown));
        payload.insert("blocked".to_string(), json!(plan.blocked));
        payload.insert("tools".to_string(), Value::Array(tools_reply));
        payload.insert("still_deferred".to_string(), json!(still_deferred));
        if !plan.load.is_empty() {
            payload.insert(
                "hint".to_string(),
                Value::String(trace_mcp::presets::LOAD_TOOLS_HINT.to_string()),
            );
        }
        frames.push(tool_text_response(id, &Value::Object(payload)));
        frames
    }

    fn excluded_batch_call(&self, msg: &Value) -> Option<String> {
        let calls = msg
            .get("params")?
            .get("arguments")?
            .get("calls")?
            .as_array()?;
        calls.iter().find_map(|call| {
            let tool = call.get("tool").and_then(Value::as_str)?;
            if self.filter.is_excluded(tool) {
                Some(tool.to_string())
            } else {
                None
            }
        })
    }

    fn request_tools_list(&mut self) -> Option<Vec<Value>> {
        self.prime_seq += 1;
        let id = format!("{PRIME_ID_PREFIX}{}", self.prime_seq);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/list",
            "params": {},
        });
        let sid = self.session_id.clone();
        let mut value = self
            .post_mcp(&request, sid.as_deref(), PRIME_TIMEOUT_MS)
            .ok()
            .flatten()?;
        let tools = value.get_mut("result")?.get_mut("tools")?.as_array_mut()?;
        Some(std::mem::take(tools))
    }

    /// Make sure the daemon's advertised tool names are known before
    /// answering `load_tools` / `get_preset_info` (a session that started local
    /// and swapped to proxy never saw the daemon's `tools/list`).
    fn ensure_daemon_tool_names(&mut self) {
        if !self.daemon_tool_names.is_empty() {
            return;
        }
        if let Some(tools) = self.request_tools_list() {
            self.daemon_tool_names = capture_daemon_tool_names(&tools);
        }
    }

    /// Fetch descriptions/schemas only for the tools a `load_tools` call is
    /// echoing back; the response stays transient.
    fn fetch_tool_summaries(&mut self, wanted: &[String]) -> HashMap<String, ToolSummary> {
        if wanted.is_empty() {
            return HashMap::new();
        }
        let wanted_set: HashSet<&str> = wanted.iter().map(String::as_str).collect();
        let Some(tools) = self.request_tools_list() else {
            return HashMap::new();
        };
        tools
            .iter()
            .filter_map(|tool| capture_tool_summary(tool, &wanted_set))
            .map(|summary| (summary.name.clone(), summary))
            .collect()
    }

    // ── Response shaping ────────────────────────────────────────────────

    fn shape_response(&mut self, outcome: Option<Value>, list_request: bool) -> Vec<Value> {
        let Some(mut value) = outcome else {
            return Vec::new();
        };
        if list_request {
            self.capture_and_filter_tools(&mut value);
        }
        vec![value]
    }

    fn capture_and_filter_tools(&mut self, value: &mut Value) {
        let Some(result) = value.get_mut("result").and_then(Value::as_object_mut) else {
            return;
        };
        let Some(Value::Array(tools)) = result.get_mut("tools") else {
            return;
        };
        self.daemon_tool_names = capture_daemon_tool_names(tools);
        let before = tools.len();
        let filter = Arc::clone(&self.filter);
        tools.retain(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .map(|name| filter.allowed(name))
                .unwrap_or(true)
        });
        if tools.len() != before {
            eprintln!(
                "trace-mcp (rust) proxy: filtered tools/list to session preset ({} of {} kept)",
                tools.len(),
                before
            );
        }
    }

    // ── Transport ───────────────────────────────────────────────────────

    fn mcp_path(&self) -> String {
        let mut path = format!("/mcp?project={}", client::url_encode(&self.project_root));
        if let Some(worktree) = &self.worktree_hint {
            path.push_str(&format!("&worktree={}", client::url_encode(worktree)));
        }
        path.push_str(&format!("&surface=full&pid={}", std::process::id()));
        if !self.preset_name.is_empty() {
            path.push_str(&format!(
                "&preset={}",
                client::url_encode(&self.preset_name)
            ));
        }
        path
    }

    /// Bearer token headers for state-changing `/api/*` calls. Empty when the
    /// daemon has not written its token file yet (older daemon).
    fn auth_headers(&self) -> Vec<(String, String)> {
        trace_config::paths::read_daemon_token(&self.paths)
            .map(|token| vec![("X-Trace-Token".to_string(), token)])
            .unwrap_or_default()
    }

    fn mcp_headers(&self, session_id: Option<&str>) -> Vec<(String, String)> {
        mcp_headers(&self.project_root, session_id)
    }

    fn post_raw(
        &self,
        msg: &Value,
        session_id: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Response, AttemptError> {
        let body = serde_json::to_vec(msg)
            .map_err(|err| AttemptError::Protocol(format!("serialize request: {err}")))?;
        let headers = self.mcp_headers(session_id);
        client::request(
            self.port,
            "POST",
            &self.mcp_path(),
            &headers,
            Some(&body),
            Duration::from_millis(timeout_ms.max(1)),
        )
        .map_err(AttemptError::Transport)
    }

    fn post_mcp_no_retry(
        &self,
        msg: &Value,
        session_id: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Option<Value>, AttemptError> {
        interpret_mcp_response(self.post_raw(msg, session_id, timeout_ms)?)
    }

    fn post_mcp(
        &self,
        msg: &Value,
        session_id: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Option<Value>, AttemptError> {
        let body = serde_json::to_vec(msg)
            .map_err(|err| AttemptError::Protocol(format!("serialize request: {err}")))?;
        let headers = self.mcp_headers(session_id);
        let path = self.mcp_path();
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            let outcome = client::request(
                self.port,
                "POST",
                &path,
                &headers,
                Some(&body),
                Duration::from_millis(timeout_ms.max(1)),
            )
            .map_err(AttemptError::Transport)
            .and_then(interpret_mcp_response);
            match outcome {
                Ok(value) => return Ok(value),
                Err(err) => {
                    if attempt < MAX_SEND_ATTEMPTS && err.is_transient() {
                        let delay_ms =
                            (INITIAL_RETRY_DELAY_MS << (attempt - 1)).min(MAX_RETRY_DELAY_MS);
                        std::thread::sleep(Duration::from_millis(delay_ms));
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    /// Best-effort project + client registration with the daemon.
    fn register_with_daemon(&self) {
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        headers.extend(self.auth_headers());
        let project_body = json!({ "root": self.project_root }).to_string();
        let _ = client::request(
            self.port,
            "POST",
            "/api/projects",
            &headers,
            Some(project_body.as_bytes()),
            Duration::from_millis(REGISTER_TIMEOUT_MS),
        );
        let client_body = json!({
            "id": self.client_id,
            "project": self.project_root,
            "transport": "stdio-proxy",
            "pid": std::process::id(),
        })
        .to_string();
        let _ = client::request(
            self.port,
            "POST",
            "/api/clients",
            &headers,
            Some(client_body.as_bytes()),
            Duration::from_millis(REGISTER_TIMEOUT_MS),
        );
    }
}

// ── Pure helpers ────────────────────────────────────────────────────────

fn mcp_headers(project_root: &str, session_id: Option<&str>) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        (
            "Accept".to_string(),
            "application/json, text/event-stream".to_string(),
        ),
        ("X-Trace-Project".to_string(), project_root.to_string()),
    ];
    if let Some(session_id) = session_id {
        headers.push(("mcp-session-id".to_string(), session_id.to_string()));
    }
    headers
}

pub fn is_initialize_request(msg: &Value) -> bool {
    message_method(msg) == Some("initialize") && msg.get("id").is_some_and(|id| !id.is_null())
}

fn pre_initialize_response(msg: &Value) -> Vec<Value> {
    let Some(id) = message_id(msg) else {
        return Vec::new();
    };
    let method = message_method(msg).unwrap_or("");
    if method == "ping" {
        return vec![json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {},
        })];
    }
    vec![method_not_found(
        &id,
        &format!("Server not initialized; method \"{method}\" requires initialize first"),
    )]
}

fn message_method(msg: &Value) -> Option<&str> {
    msg.get("method").and_then(Value::as_str)
}

fn message_id(msg: &Value) -> Option<Value> {
    msg.get("id").filter(|id| !id.is_null()).cloned()
}

fn tool_call_name(msg: &Value) -> Option<&str> {
    if message_method(msg) != Some("tools/call") {
        return None;
    }
    msg.get("params")?.get("name")?.as_str()
}

fn capture_daemon_tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn capture_tool_summary(tool: &Value, wanted: &HashSet<&str>) -> Option<ToolSummary> {
    let name = tool.get("name").and_then(Value::as_str)?;
    if !wanted.contains(name) {
        return None;
    }
    Some(ToolSummary {
        name: name.to_string(),
        description: tool
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        input_schema: tool.get("inputSchema").cloned(),
    })
}

/// The daemon's `/mcp` session router rejects stale/missing sessions with a
/// 404 carrying one of these messages; other 404s (project resolution errors)
/// must propagate instead of triggering a reinitialize loop.
fn is_session_lost_body(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("session not found")
        || lower.contains("session expired")
        || lower.contains("reinitialize required")
}

fn interpret_mcp_response(res: Response) -> Result<Option<Value>, AttemptError> {
    match res.status {
        200..=299 => {
            if res.body.iter().all(|byte| byte.is_ascii_whitespace()) {
                return Ok(None);
            }
            client::parse_mcp_body(&res.body).map(Some).ok_or_else(|| {
                AttemptError::Protocol(format!("invalid JSON-RPC response body: {}", res.text()))
            })
        }
        404 if is_session_lost_body(&res.text()) => Err(AttemptError::SessionLost(res.text())),
        status => Err(AttemptError::Http {
            status,
            body: res.text(),
        }),
    }
}

/// Total proxy-initialize budget given the base and one readiness probe,
/// mirroring TS `computeProxyTimeoutMs`:
/// - unreachable (`None`): base (dead-fast path);
/// - starting / alive-but-busy: base + warmup grace (capped);
/// - reachable: base + RTT-scaled load extra (capped).
fn compute_proxy_timeout_ms(base_ms: u64, readiness: &Readiness, grace_ms: u64) -> u64 {
    if readiness.starting || readiness.busy {
        return base_ms.saturating_add(grace_ms).min(PROXY_ABSOLUTE_MAX_MS);
    }
    let extra = readiness
        .rtt_ms
        .saturating_mul(LOAD_RTT_FACTOR)
        .min(MAX_LOAD_EXTRA_MS);
    base_ms.saturating_add(extra).min(PROXY_ABSOLUTE_MAX_MS)
}

fn progress_changed(prev: Option<(i64, i64)>, curr: Option<(i64, i64)>) -> bool {
    match (prev, curr) {
        (Some(prev), Some(curr)) => prev != curr,
        _ => true,
    }
}

/// Adaptive proxy-initialize POST mirroring `src/daemon/router/proxy-timeout.ts`.
///
/// A silent daemon keeps the base budget (dead fast path). A reachable daemon
/// gets `base + rtt * 4` (capped). An alive-but-busy daemon gets the full
/// warmup grace in one budget. A `starting` daemon is waited on in slices and
/// each further slice is granted only while `/health` startup progress moves
/// (or carries no progress signal); a stalled slice, or the one last slice
/// granted after startup finishes, falls back to the caller's local mode.
fn post_initialize_adaptive(
    port: u16,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
    base_ms: u64,
    grace_ms: u64,
) -> Result<Response, HttpError> {
    let armed = Instant::now();
    let readiness = match client::probe_readiness(port) {
        None => {
            return client::request(
                port,
                "POST",
                path,
                headers,
                Some(body),
                Duration::from_millis(base_ms.max(1)),
            );
        }
        Some(readiness) => readiness,
    };
    if !readiness.starting {
        // Reachable or alive-but-busy: one total budget, no slicing.
        let total = compute_proxy_timeout_ms(base_ms, &readiness, grace_ms).max(1);
        return client::request(
            port,
            "POST",
            path,
            headers,
            Some(body),
            Duration::from_millis(total),
        );
    }

    let cap_ms = compute_proxy_timeout_ms(base_ms, &readiness, grace_ms).max(1);
    let (tx, rx) = mpsc::channel();
    {
        let path = path.to_string();
        let headers = headers.to_vec();
        let body = body.to_vec();
        std::thread::spawn(move || {
            let result = client::request(
                port,
                "POST",
                &path,
                &headers,
                Some(&body),
                Duration::from_millis(cap_ms),
            );
            let _ = tx.send(result);
        });
    }

    let cap_at = armed + Duration::from_millis(cap_ms);
    let mut deadline = armed + Duration::from_millis(WARMUP_PROGRESS_SLICE_MS.min(cap_ms));
    let mut progress = readiness.progress;
    let mut post_starting_slice_used = false;

    loop {
        let now = Instant::now();
        if now >= deadline {
            let Some(current) = client::probe_readiness(port) else {
                return Err(HttpError::Timeout);
            };
            if post_starting_slice_used {
                return Err(HttpError::Timeout);
            }
            if current.starting {
                if !progress_changed(progress, current.progress) {
                    return Err(HttpError::Timeout);
                }
                progress = current.progress;
            } else {
                // Startup finished (or /health is now busy): grant one last
                // slice bounded by the cap, then fall back.
                post_starting_slice_used = true;
            }
            let check_now = Instant::now();
            let next = (check_now + Duration::from_millis(WARMUP_PROGRESS_SLICE_MS)).min(cap_at);
            if next <= check_now {
                return Err(HttpError::Timeout);
            }
            deadline = next;
            continue;
        }
        match rx.recv_timeout(deadline.saturating_duration_since(now)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(HttpError::Io("initialize worker exited".to_string()))
            }
        }
    }
}

// ── Project routing ─────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ResolvedProjectTarget {
    pub root: String,
    pub worktree_hint: Option<String>,
}

fn same_path(a: &Path, b: &Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| trace_core::normalize_abs(a));
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| trace_core::normalize_abs(b));
    ca == cb
}

/// Linked git worktree containing `dir`: `(main_root, worktree_root)`.
fn linked_worktree(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut cur = trace_core::normalize_abs(dir);
    loop {
        let git = cur.join(".git");
        if git.is_file() {
            let main_root = project_root::detect_git_worktree(&cur)?;
            return Some((main_root, cur));
        }
        if git.is_dir() {
            return None;
        }
        let parent = cur.parent()?.to_path_buf();
        if parent == cur {
            return None;
        }
        cur = parent;
    }
}

/// Independent nested checkout inside a known project root: a directory
/// strictly below `known` carrying its own `.git` (a directory, or a worktree
/// file other than this session's linked worktree) must not inherit the
/// container's index. Mirrors TS `nestedGitRoot`.
fn nested_git_root(cwd: &Path, known: &Path, linked_root: Option<&Path>) -> Option<PathBuf> {
    let boundary = trace_core::normalize_abs(known);
    let mut dir = trace_core::normalize_abs(cwd);
    let rel = dir.strip_prefix(&boundary).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    while dir != boundary {
        if let Ok(meta) = std::fs::metadata(dir.join(".git")) {
            let is_dir = meta.is_dir();
            let is_file = meta.is_file();
            let is_linked_self = linked_root.is_some_and(|root| same_path(&dir, root));
            if is_dir || (is_file && !is_linked_self) {
                return Some(dir);
            }
        }
        let parent = dir.parent()?.to_path_buf();
        if parent == dir {
            break;
        }
        dir = parent;
    }
    None
}

/// Resolve the project root this session binds to: a registered ancestor
/// (nested package in a monorepo / registered subproject), an independent
/// nested git checkout below it, or the canonical repo behind a linked git
/// worktree. Mirrors TS `ProxyBackend.resolveProjectRoot`.
pub fn resolve_proxy_project_root(paths: &Paths, requested: &str) -> ResolvedProjectTarget {
    let requested_path = trace_core::normalize_abs(Path::new(requested));
    let requested_str = requested_path.to_string_lossy().into_owned();
    let linked = linked_worktree(&requested_path);
    let known =
        registry::resolve_registered_ancestor(paths, &requested_path).map(|entry| entry.root);

    if let Some(known_root) = known {
        let known_path = PathBuf::from(&known_root);
        if let Some(independent) = nested_git_root(
            &requested_path,
            &known_path,
            linked.as_ref().map(|(_, worktree)| worktree.as_path()),
        ) {
            let worktree_hint = linked
                .as_ref()
                .filter(|(main_root, _)| same_path(main_root, &independent))
                .map(|(_, worktree)| worktree.to_string_lossy().into_owned());
            return ResolvedProjectTarget {
                root: independent.to_string_lossy().into_owned(),
                worktree_hint,
            };
        }
        if let Some((main_root, worktree_root)) = &linked {
            if same_path(&known_path, main_root) {
                return ResolvedProjectTarget {
                    root: known_root,
                    worktree_hint: Some(worktree_root.to_string_lossy().into_owned()),
                };
            }
        }
        return ResolvedProjectTarget {
            root: known_root,
            worktree_hint: None,
        };
    }

    if let Some((main_root, worktree_root)) = linked {
        return ResolvedProjectTarget {
            root: main_root.to_string_lossy().into_owned(),
            worktree_hint: Some(worktree_root.to_string_lossy().into_owned()),
        };
    }

    ResolvedProjectTarget {
        root: requested_str,
        worktree_hint: None,
    }
}

/// One real MCP handshake against the daemon (used only by re-adoption after a
/// wedged daemon): true when `/mcp` answered `initialize` with a result.
pub fn probe_mcp_handshake(port: u16, project_root: &str) -> bool {
    let path = format!("/mcp?project={}", client::url_encode(project_root));
    let headers = mcp_headers(project_root, None);
    let body = json!({
        "jsonrpc": "2.0",
        "id": "readopt-probe",
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "trace-mcp-readopt-probe", "version": "0" },
        },
    })
    .to_string();
    let Ok(res) = client::request(
        port,
        "POST",
        &path,
        &headers,
        Some(body.as_bytes()),
        Duration::from_millis(5_000),
    ) else {
        return false;
    };
    let session_id = res.header("mcp-session-id").map(str::to_string);
    let ok = res.is_success() && res.text().contains("\"result\"");
    if let Some(session_id) = session_id {
        let delete_headers = mcp_headers(project_root, Some(&session_id));
        let _ = client::request(
            port,
            "DELETE",
            &path,
            &delete_headers,
            None,
            Duration::from_millis(5_000),
        );
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readiness(starting: bool, busy: bool, rtt_ms: u64) -> Readiness {
        Readiness {
            starting,
            busy,
            pid: None,
            progress: None,
            rtt_ms,
            data_dir: None,
        }
    }

    #[test]
    fn tool_capture_keeps_names_only_and_selects_details_on_demand() {
        let tools = vec![
            json!({
                "name": "search",
                "description": "find symbols",
                "inputSchema": { "type": "object" }
            }),
            json!({ "name": "no_schema" }),
            json!({ "description": "nameless" }),
        ];
        assert_eq!(
            capture_daemon_tool_names(&tools),
            vec!["search".to_string(), "no_schema".to_string()]
        );
        let wanted: HashSet<&str> = ["search"].into_iter().collect();
        let summary = capture_tool_summary(&tools[0], &wanted).expect("wanted summary");
        assert_eq!(summary.name, "search");
        assert_eq!(summary.description.as_deref(), Some("find symbols"));
        assert!(summary.input_schema.is_some());
        assert!(capture_tool_summary(&tools[1], &wanted).is_none());
    }

    #[test]
    fn timeout_formulas_match_ts() {
        let ready = |rtt_ms| readiness(false, false, rtt_ms);
        assert_eq!(compute_proxy_timeout_ms(1_000, &ready(0), 20_000), 1_000);
        assert_eq!(compute_proxy_timeout_ms(1_000, &ready(50), 20_000), 1_200);
        assert_eq!(
            compute_proxy_timeout_ms(1_000, &ready(10_000), 20_000),
            10_000
        );
        assert_eq!(
            compute_proxy_timeout_ms(1_000, &readiness(false, true, 500), 20_000),
            21_000
        );
        assert_eq!(
            compute_proxy_timeout_ms(1_000, &readiness(true, false, 0), 20_000),
            21_000
        );
        assert_eq!(
            compute_proxy_timeout_ms(100_000, &readiness(true, false, 0), 50_000),
            PROXY_ABSOLUTE_MAX_MS
        );
    }

    #[test]
    fn session_lost_messages_only() {
        assert!(is_session_lost_body(
            r#"{"error":{"message":"Session not found"}}"#
        ));
        assert!(is_session_lost_body(
            r#"{"error":{"message":"Session expired, reinitialize required"}}"#
        ));
        assert!(!is_session_lost_body(
            r#"{"jsonrpc":"2.0","error":{"code":-32002,"message":"Project not registered"}}"#
        ));
    }

    #[test]
    fn progress_change_semantics() {
        assert!(progress_changed(None, None));
        assert!(progress_changed(Some((0, 3)), None));
        assert!(progress_changed(Some((0, 3)), Some((1, 3))));
        assert!(!progress_changed(Some((1, 3)), Some((1, 3))));
    }

    #[test]
    fn initialize_detection() {
        assert!(is_initialize_request(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize"})
        ));
        assert!(!is_initialize_request(
            &json!({"jsonrpc":"2.0","method":"initialize"})
        ));
        assert!(!is_initialize_request(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
        ));
    }

    #[test]
    fn pre_initialize_requests_avoid_daemon_session_error() {
        assert!(pre_initialize_response(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {}
        }))
        .is_empty());

        let ping = pre_initialize_response(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "ping"
        }));
        assert_eq!(ping, vec![json!({"jsonrpc": "2.0", "id": 7, "result": {}})]);

        let discover = pre_initialize_response(&json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "server/discover",
            "params": {}
        }));
        assert_eq!(discover.len(), 1);
        assert_eq!(discover[0]["id"], 0);
        assert_eq!(discover[0]["error"]["code"], -32601);
        assert!(discover[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("requires initialize first"));
    }
}
