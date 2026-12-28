// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP Streamable-HTTP endpoint (`/mcp`) plus the pure project-resolution
//! chain and JSON-RPC error envelopes shared with contract tests.
//!
//! Transport subset implemented here:
//! - `POST /mcp` with either `application/json` or `text/event-stream`
//!   responses (SSE chosen when the client accepts `text/event-stream`),
//! - `GET /mcp` opens a chunked SSE stream bound to a session,
//! - `DELETE /mcp` terminates the session and its tracked client entry,
//! - `mcp-session-id` header assigned on `initialize` and required afterwards,
//! - notification requests (no `id`) answer `202 Accepted` with no body.
//!
//! Project resolution precedence mirrors `src/daemon/mcp-project-router.ts`:
//! query `?project=` → `X-Trace-Project` header → body
//! `params._meta["traceMcp/projectRoot"]` → tracked client `clientInfo.name` →
//! sole registered project → 404/400 JSON-RPC errors. Dangerous hints
//! (filesystem root, home, system dirs, trace state) are dropped and logged;
//! if resolution then fails, the 404 names the rejected root.

use std::cell::RefCell;
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use trace_core::normalize_abs;
use trace_mcp::protocol::{error, error_codes};
use trace_mcp::Server;

use crate::daemon::{ClientEntry, ProjectStatus, Session, SessionNotifier, State};
use crate::http::{self, HttpRequest, HttpResponse, SseStream};
use crate::registry::has_root_markers;
use crate::subproject;
use crate::time::{iso8601_now, now_ms, uuid_v4};

/// Reused per connection-worker thread for `tools/call` payload encoding, so
/// each request does not allocate/free a fresh text buffer. Bounded after
/// large payloads so one mega-response cannot pin memory on a warm worker.
const MAX_RETAINED_TEXT_BUF: usize = 256 * 1024;

thread_local! {
    static TEXT_BUF: RefCell<String> = const { RefCell::new(String::new()) };
}

fn with_text_buf<R>(f: impl FnOnce(&mut String) -> R) -> R {
    TEXT_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        let result = f(&mut buf);
        if buf.capacity() > MAX_RETAINED_TEXT_BUF {
            *buf = String::new();
        }
        result
    })
}

// ── Pure resolution chain ────────────────────────────────────────────────

/// Where a resolved project came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionSource {
    Query,
    Header,
    Meta,
    TrackedClient,
    SingleProject,
}

impl ResolutionSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ResolutionSource::Query => "query",
            ResolutionSource::Header => "header",
            ResolutionSource::Meta => "meta",
            ResolutionSource::TrackedClient => "tracked-client",
            ResolutionSource::SingleProject => "single-project",
        }
    }
}

/// Tracked client row consulted for `clientInfo.name` recovery.
#[derive(Debug, Clone)]
pub struct TrackedClient {
    pub name: Option<String>,
    pub project: String,
}

/// Explicit hint that named a dangerous root and was therefore dropped.
#[derive(Debug, Clone)]
pub struct IgnoredDangerousHint {
    pub project_root: String,
    pub reason: &'static str,
    pub via: ResolutionSource,
}

#[derive(Debug, Clone)]
pub enum ResolutionKind {
    Resolved {
        project_root: String,
        via: ResolutionSource,
    },
    NoProjects,
    Ambiguous {
        registered: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct ProjectResolution {
    pub kind: ResolutionKind,
    pub ignored_dangerous_hint: Option<IgnoredDangerousHint>,
}

/// Inputs for [`resolve_project_for_mcp_request`].
pub struct ResolveProjectArgs<'a> {
    pub query_project: Option<&'a str>,
    pub header_project: Option<&'a str>,
    pub body: Option<&'a Value>,
    pub projects: &'a [String],
    pub tracked_clients: &'a [TrackedClient],
    pub data_dir: &'a Path,
    /// Daemon test-context switch: allow temp fixture roots.
    pub allow_test_roots: bool,
}

/// Read `params._meta["traceMcp/projectRoot"]` from any JSON-RPC body.
pub fn extract_meta_project_root(body: &Value) -> Option<String> {
    let params = body.get("params")?;
    let meta = params.get("_meta")?;
    let value = meta.get("traceMcp/projectRoot")?;
    value
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Read `params.clientInfo.name` from an MCP initialize body.
pub fn extract_initialize_client_name(body: &Value) -> Option<String> {
    let params = body.get("params")?;
    let client_info = params.get("clientInfo")?;
    let name = client_info.get("name")?;
    name.as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// True for an MCP `initialize` request (`method === "initialize"` with a
/// non-null `id`).
pub fn is_initialize_request(body: Option<&Value>) -> bool {
    let Some(body) = body else {
        return false;
    };
    body.get("method").and_then(Value::as_str) == Some("initialize")
        && matches!(body.get("id"), Some(id) if !id.is_null())
}

/// Extract the JSON-RPC `id` for error echoes (`null` when absent/null).
pub fn extract_rpc_id(body: Option<&Value>) -> Value {
    body.and_then(|body| body.get("id"))
        .cloned()
        .filter(|id| !id.is_null())
        .unwrap_or(Value::Null)
}

fn check_hint(
    value: Option<&str>,
    via: ResolutionSource,
    ignored: &mut Option<IgnoredDangerousHint>,
    data_dir: &Path,
    allow_test_roots: bool,
) -> Option<String> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    if let Some(reason) = crate::registry::is_dangerous_root_for(value, data_dir, allow_test_roots)
    {
        if ignored.is_none() {
            *ignored = Some(IgnoredDangerousHint {
                project_root: value.to_string(),
                reason,
                via,
            });
        }
        return None;
    }
    Some(value.to_string())
}

/// Apply the full resolution precedence chain (pure, deterministic).
pub fn resolve_project_for_mcp_request(args: ResolveProjectArgs<'_>) -> ProjectResolution {
    let mut ignored: Option<IgnoredDangerousHint> = None;

    if let Some(root) = check_hint(
        args.query_project,
        ResolutionSource::Query,
        &mut ignored,
        args.data_dir,
        args.allow_test_roots,
    ) {
        return ProjectResolution {
            kind: ResolutionKind::Resolved {
                project_root: root,
                via: ResolutionSource::Query,
            },
            ignored_dangerous_hint: ignored,
        };
    }
    if let Some(root) = check_hint(
        args.header_project,
        ResolutionSource::Header,
        &mut ignored,
        args.data_dir,
        args.allow_test_roots,
    ) {
        return ProjectResolution {
            kind: ResolutionKind::Resolved {
                project_root: root,
                via: ResolutionSource::Header,
            },
            ignored_dangerous_hint: ignored,
        };
    }
    if let Some(body) = args.body {
        let meta_root = extract_meta_project_root(body);
        if let Some(root) = check_hint(
            meta_root.as_deref(),
            ResolutionSource::Meta,
            &mut ignored,
            args.data_dir,
            args.allow_test_roots,
        ) {
            return ProjectResolution {
                kind: ResolutionKind::Resolved {
                    project_root: root,
                    via: ResolutionSource::Meta,
                },
                ignored_dangerous_hint: ignored,
            };
        }
        if is_initialize_request(Some(body)) {
            if let Some(client_name) = extract_initialize_client_name(body) {
                let mut matched: Option<&str> = None;
                let mut ambiguous = false;
                for client in args.tracked_clients {
                    if client.name.as_deref() == Some(client_name.as_str())
                        && args.projects.iter().any(|root| root == &client.project)
                    {
                        if matched.is_some() {
                            ambiguous = true;
                            break;
                        }
                        matched = Some(client.project.as_str());
                    }
                }
                if !ambiguous {
                    if let Some(project) = matched {
                        return ProjectResolution {
                            kind: ResolutionKind::Resolved {
                                project_root: project.to_string(),
                                via: ResolutionSource::TrackedClient,
                            },
                            ignored_dangerous_hint: ignored,
                        };
                    }
                }
            }
        }
    }
    if args.projects.len() == 1 {
        return ProjectResolution {
            kind: ResolutionKind::Resolved {
                project_root: args.projects[0].clone(),
                via: ResolutionSource::SingleProject,
            },
            ignored_dangerous_hint: ignored,
        };
    }
    if args.projects.is_empty() {
        return ProjectResolution {
            kind: ResolutionKind::NoProjects,
            ignored_dangerous_hint: ignored,
        };
    }
    ProjectResolution {
        kind: ResolutionKind::Ambiguous {
            registered: args.projects.to_vec(),
        },
        ignored_dangerous_hint: ignored,
    }
}

// ── JSON-RPC error envelopes ─────────────────────────────────────────────

/// Reason strings for `/mcp` project-not-found JSON-RPC errors.
pub const REASON_FOLDER_MISSING: &str = "folder_missing";
pub const REASON_DANGEROUS_ROOT: &str = "dangerous_root";
pub const REASON_NO_PROJECT_MARKERS: &str = "no_project_markers";
pub const REASON_AUTO_REGISTER_FAILED: &str = "auto_register_failed";

/// Build the 404 JSON-RPC error for a project that could not be served.
pub fn build_project_not_found_error(
    project_root: &str,
    folder_missing: bool,
    danger_reason: Option<&str>,
    has_markers: bool,
    rpc_id: Value,
) -> Value {
    let (reason, message) = if folder_missing {
        (
            REASON_FOLDER_MISSING,
            format!(
                "Project folder no longer exists: {project_root}. \
                 Remove the stale registration with `trace-mcp remove {project_root}`, \
                 or point your MCP client at an existing project root."
            ),
        )
    } else if let Some(danger_reason) = danger_reason {
        (
            REASON_DANGEROUS_ROOT,
            format!(
                "Refusing to index {project_root} ({danger_reason}). \
                 Your MCP client connected with that directory as its project root — \
                 point it at a real project directory \
                 (the folder containing package.json / pyproject.toml / go.mod / .git) \
                 instead of your home or a system directory, then reconnect the client \
                 so it picks up the new root."
            ),
        )
    } else if !has_markers {
        (
            REASON_NO_PROJECT_MARKERS,
            format!(
                "Project not found: {project_root} (no package.json / pyproject.toml / .git / similar markers). \
                 Register it explicitly with `trace-mcp add {project_root}` if this really is a project root."
            ),
        )
    } else {
        (
            REASON_AUTO_REGISTER_FAILED,
            format!(
                "Project not found: {project_root}. \
                 Auto-registration failed — check the daemon log for details."
            ),
        )
    };
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "error": {
            "code": -32002,
            "message": message,
            "data": {
                "reason": reason,
                "projectRoot": project_root,
            },
        },
    })
}

/// Build the 404 JSON-RPC error when no projects are registered.
pub fn build_no_projects_error(rpc_id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "error": {
            "code": -32002,
            "message": "No projects registered with trace-mcp. Run `trace-mcp add <absolute-project-path>` (or open the desktop app) to register a project, then reconnect.",
            "data": { "reason": "no_projects_registered" },
        },
    })
}

/// Build the 400 JSON-RPC error when multiple projects are registered and no
/// hint selected one.
pub fn build_ambiguous_project_error(registered: &[String], rpc_id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "error": {
            "code": -32602,
            "message": format!(
                "Multiple projects registered — pass ?project=<absolute-path> on /mcp, \
                 set the X-Trace-Project header, or include params._meta[\"traceMcp/projectRoot\"] in the MCP initialize body. \
                 Registered roots: {}",
                registered.join(", ")
            ),
            "data": {
                "reason": "ambiguous_project",
                "registered": registered,
            },
        },
    })
}

/// Map a failed resolution to `(http_status, jsonrpc_error_body)`.
/// Naming the dropped dangerous root turns an unresolvable-session error into
/// the actionable instruction (TRA-720).
pub fn build_resolution_failure_error(
    resolution: &ProjectResolution,
    rpc_id: Value,
) -> (u16, Value) {
    if let Some(dropped) = &resolution.ignored_dangerous_hint {
        return (
            404,
            build_project_not_found_error(
                &dropped.project_root,
                false,
                Some(dropped.reason),
                false,
                rpc_id,
            ),
        );
    }
    match &resolution.kind {
        ResolutionKind::NoProjects => (404, build_no_projects_error(rpc_id)),
        ResolutionKind::Ambiguous { registered } => {
            (400, build_ambiguous_project_error(registered, rpc_id))
        }
        ResolutionKind::Resolved { .. } => (200, Value::Null),
    }
}

fn session_not_found_response() -> HttpResponse {
    HttpResponse::json(
        404,
        &json!({
            "jsonrpc": "2.0",
            "error": { "code": -32000, "message": "Session not found" },
            "id": null,
        }),
    )
}

fn session_expired_response() -> HttpResponse {
    HttpResponse::json(
        404,
        &json!({
            "jsonrpc": "2.0",
            "error": { "code": -32000, "message": "Session expired, reinitialize required" },
            "id": null,
        }),
    )
}

fn parse_error_response(detail: &str) -> HttpResponse {
    HttpResponse::json(
        400,
        &error(
            Value::Null,
            error_codes::PARSE_ERROR,
            "Parse error",
            Some(json!({ "detail": detail })),
        ),
    )
}

fn invalid_request_response() -> HttpResponse {
    HttpResponse::json(
        400,
        &error(
            Value::Null,
            error_codes::INVALID_REQUEST,
            "Invalid Request: expected a JSON object",
            None,
        ),
    )
}

// ── Session mode hints ────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct SessionModeHints {
    full_surface: bool,
    preset: Option<String>,
    worktree: Option<String>,
    /// `?pid=<pid>` — stdio proxy process that owns the session.
    pid: Option<i64>,
}

fn parse_session_modes(query: &[(String, String)]) -> SessionModeHints {
    let full_surface = query
        .iter()
        .any(|(key, value)| key == "surface" && value == "full");
    let preset = query
        .iter()
        .find(|(key, value)| key == "preset" && !value.is_empty())
        .map(|(_, value)| value.clone());
    let worktree = query
        .iter()
        .find(|(key, value)| key == "worktree" && !value.is_empty())
        .map(|(_, value)| value.clone());
    let pid = query
        .iter()
        .find(|(key, _)| key == "pid")
        .and_then(|(_, value)| value.parse().ok());
    SessionModeHints {
        full_surface,
        preset,
        worktree,
        pid,
    }
}

// ── Entry point ──────────────────────────────────────────────────────────

/// Route a `/mcp` request (all HTTP methods) and write the response.
pub(crate) fn handle_mcp(state: &Arc<State>, request: HttpRequest, writer: &mut TcpStream) {
    match request.method.as_str() {
        "POST" => {
            let response = handle_mcp_post(state, &request);
            let _ = http::write_response(writer, &response);
        }
        "GET" => handle_mcp_get(state, &request, writer),
        "DELETE" => {
            let response = handle_mcp_delete(state, &request);
            let _ = http::write_response(writer, &response);
        }
        _ => {
            let response = HttpResponse::json(405, &json!({"error": "Method not allowed"}))
                .header("Allow", "GET, POST, DELETE");
            let _ = http::write_response(writer, &response);
        }
    }
}

fn mcp_success_response_wire(
    response_json: Vec<u8>,
    request: &HttpRequest,
    session_id: Option<&str>,
) -> HttpResponse {
    let mut response = if request.accepts_event_stream() {
        let mut resp = HttpResponse::text(
            200,
            "text/event-stream",
            http::sse_message_frame(&response_json),
        );
        resp.set_header("Cache-Control", "no-cache");
        resp
    } else {
        HttpResponse::json_bytes(200, response_json)
    };
    if let Some(session_id) = session_id {
        response.set_header("mcp-session-id", session_id);
    }
    response
}

fn handle_mcp_post(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let parse_result: Result<Option<Value>, serde_json::Error> = if request.body.is_empty() {
        Ok(None)
    } else {
        serde_json::from_slice(&request.body).map(Some)
    };
    let session_id = request
        .header("mcp-session-id")
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if let Some(session_id) = session_id {
        let Some(session) = state.session_get(session_id) else {
            return session_not_found_response();
        };
        session.touch();
        let parsed = match parse_result {
            Ok(Some(value)) => value,
            Ok(None) => return parse_error_response("empty request body"),
            Err(err) => return parse_error_response(&err.to_string()),
        };
        if !parsed.is_object() {
            return invalid_request_response();
        }
        let mut response_json = Vec::new();
        let mut branch_answered = false;
        if let Some(route) = &session.worktree_route {
            if let Some(routed) =
                try_worktree_call(state, &session, &parsed, route, &session.canonical_db)
            {
                response_json = routed;
                branch_answered = true;
            }
        }
        let mut has_response = branch_answered;
        let mut notifications = Vec::new();
        if !branch_answered {
            let (written, drained) = with_text_buf(|text_buf| {
                let server = session.server.lock().unwrap_or_else(|e| e.into_inner());
                let written = server.write_message_response(&parsed, &mut response_json, text_buf);
                let drained = server.take_notifications();
                (written, drained)
            });
            has_response = written;
            notifications = drained;
            if has_response {
                if let Some(route) = &session.worktree_route {
                    enrich_canonical_response(state, &parsed, route, &mut response_json);
                }
            }
        }
        // Upstream project-runtime activity accounting.
        if has_response && parsed.get("method").and_then(Value::as_str) == Some("tools/call") {
            let success = serde_json::from_slice::<Value>(&response_json)
                .map(|value| {
                    value.get("error").is_none()
                        && value
                            .get("result")
                            .and_then(|result| result.get("isError"))
                            .and_then(Value::as_bool)
                            != Some(true)
                })
                .unwrap_or(false);
            state.record_tool_call(&session.project_root, success);
        }
        if has_response {
            if request.accepts_event_stream() {
                // Server-initiated notifications (e.g. tools/list_changed after
                // load_tools) precede the response frame on the POST SSE
                // stream, mirroring the TS SDK transport order.
                let mut body = Vec::with_capacity(response_json.len() + 64);
                for notification in &notifications {
                    if let Ok(json) = serde_json::to_vec(notification) {
                        body.extend_from_slice(&http::sse_message_frame(&json));
                    }
                }
                body.extend_from_slice(&http::sse_message_frame(&response_json));
                let mut response = HttpResponse::text(200, "text/event-stream", body);
                response.set_header("Cache-Control", "no-cache");
                return response;
            }
            for notification in notifications {
                session.push_notification(notification);
            }
            return mcp_success_response_wire(response_json, request, None);
        }
        // Notification-only request (202): any queued server notifications ride
        // the standalone GET stream instead.
        for notification in notifications {
            session.push_notification(notification);
        }
        return HttpResponse::empty(202);
    }

    // No session id: only POST initialize opens a new session; everything else
    // is the recoverable "reinitialize" 404 contract.
    let Ok(Some(parsed)) = parse_result else {
        return session_expired_response();
    };
    if !is_initialize_request(Some(&parsed)) {
        return session_expired_response();
    }
    create_session_response(state, request, &parsed)
}

fn create_session_response(
    state: &Arc<State>,
    request: &HttpRequest,
    body: &Value,
) -> HttpResponse {
    let rpc_id = extract_rpc_id(Some(body));
    let projects: Vec<String> = state.registry.roots();
    let tracked_clients: Vec<TrackedClient> = {
        let guard = state.clients.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .map(|client| TrackedClient {
                name: client.name.clone(),
                project: client.project.clone(),
            })
            .collect()
    };
    let resolution = resolve_project_for_mcp_request(ResolveProjectArgs {
        query_project: request.query_param("project"),
        header_project: request.header("x-trace-project"),
        body: Some(body),
        projects: &projects,
        tracked_clients: &tracked_clients,
        data_dir: &state.config.data_dir,
        allow_test_roots: state.config.allow_test_roots,
    });
    if let Some(ignored) = &resolution.ignored_dangerous_hint {
        eprintln!(
            "trace-daemon: ignored dangerous project hint {} ({}, {}) — resolved without it",
            ignored.project_root,
            ignored.reason,
            ignored.via.as_str()
        );
    }
    let requested_root = match &resolution.kind {
        ResolutionKind::Resolved { project_root, via } => {
            if *via == ResolutionSource::TrackedClient {
                eprintln!(
                    "trace-daemon: recovered project {project_root} from tracked client clientInfo.name"
                );
            }
            project_root.clone()
        }
        ResolutionKind::NoProjects | ResolutionKind::Ambiguous { .. } => {
            // TRA-1791: no project to attribute the failure to, so record it
            // in the daemon-global telemetry snapshot. Never breaks handling.
            let kind = match &resolution.kind {
                ResolutionKind::NoProjects => crate::telemetry::KIND_NO_PROJECTS,
                _ => crate::telemetry::KIND_AMBIGUOUS,
            };
            let hint = resolution
                .ignored_dangerous_hint
                .as_ref()
                .map(|hint| (hint.project_root.as_str(), hint.reason));
            state.telemetry.record(&state.config.data_dir, kind, hint);
            let (status, body) = build_resolution_failure_error(&resolution, rpc_id);
            return HttpResponse::json(status, &body);
        }
    };

    // Resolve to the deepest KNOWN root: a registered subproject (topology.db
    // `subprojects.repo_root` or a deeper registry entry) wins over its
    // container ancestor so the session serves the subproject's scoped index
    // instead of the container's mixed blob (#209). Falls back to the raw
    // requested root when nothing covers it.
    let project_root = subproject::resolve_deepest_known_root(
        &requested_root,
        state.registry.resolve_ancestor_root(&requested_root),
        &state.config.data_dir,
    )
    .unwrap_or_else(|| {
        normalize_abs(Path::new(&requested_root))
            .to_string_lossy()
            .into_owned()
    });
    let folder_missing = !Path::new(&project_root).exists();
    let danger_reason = if folder_missing {
        None
    } else {
        state.dangerous_root_reason(&project_root)
    };
    let quarantine_entry = if folder_missing {
        None
    } else {
        state.quarantine.get(&project_root)
    };
    let has_markers = !folder_missing && has_root_markers(Path::new(&project_root));
    let is_registered = state.registry.contains(&project_root);
    // A user-registered subproject (topology.db) is served read-mostly: no
    // registry.json entry, no registry write; re-resolved from topology.db on
    // every connect (#209, `asSubproject` in `src/cli.ts`).
    let as_subproject = !folder_missing
        && !is_registered
        && subproject::is_known_subproject(&project_root, &state.config.data_dir);
    // Candidate for the one-time auto-registration notice: the root was absent
    // from registry.json before this session (mirrors `AutoRegisterNotice`).
    let was_registered = is_registered;
    // GH#1371 / TRA-1881: `auto_register.mode: "never"` (or `"ask"`) disables
    // fresh implicit registrations; an already-registered root still resolves.
    // Read-mostly subprojects never touch `registry.json` (TS `persist:false`
    // skips the `setupProject` gate), so the mode does not block them.
    let auto_mode = crate::config::auto_register_mode(&state.config.data_dir);
    let auto_register_disabled = !is_registered && !as_subproject && auto_mode.disables_implicit();
    let can_auto_add = !folder_missing
        && danger_reason.is_none()
        && quarantine_entry.is_none()
        && (has_markers || as_subproject || is_registered)
        && !auto_register_disabled;

    if state.is_project_deleting(&project_root) {
        return HttpResponse::json(503, &json!({"error": "project is stopping"}));
    }
    let runtime_existing = state.runtime_by_root(&project_root);
    // Answer the structured quarantine error regardless of whether an errored
    // runtime is still resident from the same daemon run (e.g. a load that
    // quarantined mid-flight), otherwise the response flips from 404/-32002 to
    // a generic load failure depending on whether an idle sweep already evicted
    // that runtime. A resident Ready project is never quarantined in normal
    // flows, so only skip the branch when the runtime is genuinely ready.
    let has_ready_runtime = runtime_existing
        .as_ref()
        .map(|runtime| runtime.status() == ProjectStatus::Ready)
        .unwrap_or(false);
    if !has_ready_runtime {
        if let Some(entry) = &quarantine_entry {
            return HttpResponse::json(
                404,
                &json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "error": {
                        "code": -32002,
                        "message": format!(
                            "Project {} is quarantined: {}. Run an explicit reindex or re-add it after fixing the limit, or remove it.",
                            entry.root, entry.message
                        ),
                        "data": {
                            "reason": "project_quarantined",
                            "projectRoot": entry.root,
                        },
                    },
                }),
            );
        }
    }
    if runtime_existing.is_none() && !can_auto_add {
        let body = build_project_not_found_error(
            &project_root,
            folder_missing,
            danger_reason,
            has_markers,
            rpc_id,
        );
        return HttpResponse::json(404, &body);
    }
    // Register an unregistered root (or re-register an auto-addable root whose
    // previous rollback removed the row) before load_project so a retry can run.
    // Known subprojects stay unregistered (read-mostly).
    if !is_registered && !as_subproject && can_auto_add {
        let db_path = state.default_db_path(&project_root);
        if let Err(err) = state
            .registry
            .register(&project_root, db_path.to_string_lossy().as_ref())
        {
            eprintln!("trace-daemon: auto-register failed for {project_root}: {err}");
            let body =
                build_project_not_found_error(&project_root, false, None, has_markers, rpc_id);
            return HttpResponse::json(404, &body);
        }
        eprintln!("trace-daemon: auto-registered project {project_root} on first MCP connect");
    } else if as_subproject && runtime_existing.is_none() {
        eprintln!(
            "trace-daemon: auto-served registered subproject {project_root} read-mostly on first MCP connect"
        );
    }
    // Creates, waits for an in-flight load, or re-attempts a runtime that
    // previously settled in Error (e.g. folder restored / lock cleared).
    // Known subprojects are served read-mostly without a registry row.
    let runtime = if as_subproject {
        state.load_read_mostly_project(&project_root)
    } else {
        state.load_project(&project_root)
    };
    let status = runtime.wait_settled(&state.shutting_down);
    match status {
        ProjectStatus::Ready => {
            if state.is_project_deleting(&project_root) {
                return HttpResponse::json(503, &json!({"error": "project is stopping"}));
            }
        }
        ProjectStatus::Error(err) => {
            if !is_registered {
                // Auto-registration rolled back: evict the Error runtime too so
                // the next connect can register and load cleanly. A read-mostly
                // subproject was never registered, so only the runtime is evicted.
                if !runtime.read_mostly {
                    state.registry.unregister(&runtime.root);
                }
                runtime.release_holder();
                state.remove_runtime_if_current(&runtime.root, &runtime);
                let body =
                    build_project_not_found_error(&runtime.root, false, None, has_markers, rpc_id);
                return HttpResponse::json(404, &body);
            }
            return HttpResponse::json(
                500,
                &json!({"error": format!("Project failed to load: {err}")}),
            );
        }
        ProjectStatus::Starting | ProjectStatus::Indexing => {
            let mut response =
                HttpResponse::json(503, &json!({"error": "Daemon is shutting down"}));
            response.set_header("Connection", "close");
            return response;
        }
    }

    let modes = parse_session_modes(&request.query);
    let options = crate::config::resolve_session_server_options_with_home(
        &state.config.data_dir,
        &state.config.home_dir,
        Path::new(&runtime.root),
        modes.full_surface,
        modes.preset.as_deref(),
        state.config.preset.as_deref(),
    );
    let server = match Server::with_options(&runtime.root, &runtime.db_path, options) {
        Ok(server) => server,
        Err(err) => {
            eprintln!(
                "trace-daemon: failed to open MCP server for {}: {err}",
                runtime.root
            );
            return HttpResponse::json(500, &json!({"error": "Internal server error"}));
        }
    };
    if state.is_project_deleting(&runtime.root) {
        return HttpResponse::json(503, &json!({"error": "project is stopping"}));
    }
    let mut initialize_response_json = Vec::new();
    let has_initialize_response = with_text_buf(|text_buf| {
        server.write_message_response(body, &mut initialize_response_json, text_buf)
    });
    if !has_initialize_response {
        return session_expired_response();
    }
    if state.is_project_deleting(&runtime.root) {
        return HttpResponse::json(503, &json!({"error": "project is stopping"}));
    }
    apply_auto_register_notice(
        state,
        &runtime.root,
        was_registered,
        &mut initialize_response_json,
    );
    let session = create_session(
        state,
        runtime.root.clone(),
        runtime.db_path.clone(),
        server,
        modes,
    );
    mcp_success_response_wire(initialize_response_json, request, Some(&session.id))
}

fn auto_register_notice_text(project_root: &str) -> String {
    format!(
        "Notice: trace-mcp registered and indexed {project_root} automatically, because an MCP client connected from it — no one ran `trace-mcp add` or `trace-mcp init` here. It stays in the project registry and is re-indexed as files change. Mention this to the user; if it was not intended, the way out is `trace-mcp remove {project_root}`."
    )
}

/// Append the one-time auto-registration notice to an `initialize` result.
/// Mirrors `AutoRegisterNotice.applyTo` (`auto-register-notice.ts`), placed
/// in the daemon because the Rust daemon has no stdio proxy.
fn apply_auto_register_notice(
    state: &Arc<State>,
    project_root: &str,
    was_registered: bool,
    response_json: &mut Vec<u8>,
) {
    if was_registered || response_json.is_empty() {
        return;
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(response_json) else {
        return;
    };
    let Some(result) = value.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    // protocolVersion, not instructions: instructions are absent when
    // instruction verbosity is `none`, and that session still owes the notice.
    if !matches!(result.get("protocolVersion"), Some(Value::String(_))) {
        return;
    }
    if !state.registry.claim_auto_register_notice(project_root) {
        return;
    }
    let notice = auto_register_notice_text(project_root);
    let previous = result
        .get("instructions")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let instructions = if previous.is_empty() {
        notice
    } else {
        format!("{previous}\n\n{notice}")
    };
    result.insert("instructions".into(), Value::String(instructions));
    if let Ok(bytes) = serde_json::to_vec(&value) {
        *response_json = bytes;
    }
}

fn create_session(
    state: &Arc<State>,
    project_root: String,
    canonical_db: std::path::PathBuf,
    server: Server,
    modes: SessionModeHints,
) -> Arc<Session> {
    let session_id = uuid_v4();
    let client_id = uuid_v4();
    let created_ms = now_ms();
    let pid = crate::daemon::visible_pid(modes.pid);
    let worktree_route = state
        .worktree_index
        .route_for(&project_root, modes.worktree.as_deref());
    let session = Arc::new(Session {
        id: session_id,
        project_root: project_root.clone(),
        client_id: client_id.clone(),
        server: Mutex::new(server),
        full_surface: modes.full_surface,
        preset: modes.preset,
        worktree: modes.worktree,
        worktree_route,
        canonical_db,
        notifier: Arc::new(SessionNotifier::new()),
        last_seen_ms: AtomicU64::new(created_ms),
        pid,
    });
    state.session_insert(Arc::clone(&session));
    let now = iso8601_now();
    state.clients_put(ClientEntry {
        id: client_id.clone(),
        name: None,
        project: project_root.clone(),
        transport: "http".to_string(),
        connected_at: now.clone(),
        last_seen: now,
        pid,
    });
    state.events.broadcast(&json!({
        "type": "client_connect",
        "clientId": client_id,
        "project": project_root,
    }));
    state.poke_activity(Some(&project_root));
    state.sync_sentinel_sessions(&project_root);
    session
}

/// Index-scope tools served from the branch-index copy (TS `INDEX_SCOPE`).
const WORKTREE_INDEX_SCOPE: &[&str] = &[
    "apply_codemod",
    "apply_move",
    "apply_rename",
    "assess_change_risk",
    "audit_config",
    "change_signature",
    "check_architecture",
    "check_claudemd_drift",
    "check_duplication",
    "check_edit_safe",
    "check_quality_gates",
    "check_rename",
    "compare_branches",
    "detect_antipatterns",
    "detect_ast_clones",
    "detect_communities",
    "detect_drift",
    "diff_graph_snapshots",
    "embed_repo",
    "export_graph",
    "export_security_context",
    "extract_function",
    "find_usages",
    "generate_docs",
    "generate_insights_report",
    "generate_sbom",
    "get_api_surface",
    "get_artifacts",
    "get_call_graph",
    "get_change_impact",
    "get_changed_symbols",
    "get_circular_imports",
    "get_co_changes",
    "get_code_owners",
    "get_communities",
    "get_community",
    "get_complexity_report",
    "get_complexity_trend",
    "get_context_bundle",
    "get_control_flow",
    "get_coupling",
    "get_coupling_trend",
    "get_cross_domain_deps",
    "get_cross_workspace_impact",
    "get_dataflow",
    "get_dead_code",
    "get_dependency_diagram",
    "get_diagnostics",
    "get_domain_context",
    "get_domain_map",
    "get_edge_bottlenecks",
    "get_env_vars",
    "get_file_health_timeline",
    "get_git_churn",
    "get_graph_timeline",
    "get_health_trends",
    "get_implementations",
    "get_import_graph",
    "get_index_health",
    "get_minimal_context",
    "get_outline",
    "get_package_deps",
    "get_pagerank",
    "get_plugin_registry",
    "get_project_health",
    "get_project_map",
    "get_refactor_candidates",
    "get_related_symbols",
    "get_risk_hotspots",
    "get_suggested_questions",
    "get_surprises",
    "get_symbol",
    "get_symbol_complexity_trend",
    "get_symbol_owners",
    "get_task_context",
    "get_tech_debt",
    "get_tests_for",
    "get_type_hierarchy",
    "get_untested_symbols",
    "get_workspace_map",
    "graph_query",
    "list_graph_snapshots",
    "pack_context",
    "plan_batch_change",
    "plan_refactoring",
    "predict_bugs",
    "query_by_intent",
    "refresh_co_changes",
    "register_edit",
    "reindex",
    "remove_dead_code",
    "repair_index",
    "scan_code_smells",
    "scan_security",
    "search",
    "search_text",
    "self_audit",
    "snapshot_graph",
    "taint_analysis",
    "traverse_graph",
    "verify_docs",
    "verify_index",
    "verify_patch",
    "visualize_graph",
];

fn is_index_scope_tool(name: &str) -> bool {
    WORKTREE_INDEX_SCOPE.contains(&name)
}

fn tool_response_bytes(id: &Value, payload: &Value, is_error: bool) -> Vec<u8> {
    let text = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{"type": "text", "text": text}],
            "isError": is_error
        }
    }))
    .unwrap_or_default()
}

fn tool_error_response_bytes(id: &Value, err: &trace_core::TraceError) -> Vec<u8> {
    tool_response_bytes(
        id,
        &json!({"error": {"code": err.code(), "message": err.to_string()}}),
        true,
    )
}

fn session_can_call(session: &Session, name: &str) -> bool {
    let server = session.server.lock().unwrap_or_else(|e| e.into_inner());
    server.is_tool_callable(name)
}

/// Try to answer a `tools/call` from the linked worktree's branch index.
/// Runs before the canonical server so routed requests never execute twice
/// (and write tools touch only the branch copy). Returns None when the
/// canonical server must answer instead: not ready, unknown tool on the copy,
/// or a session-gated/non-index-scope request.
fn try_worktree_call(
    state: &Arc<State>,
    session: &Session,
    parsed: &Value,
    route: &crate::worktree_delta::WorktreeLink,
    canonical_db: &Path,
) -> Option<Vec<u8>> {
    if parsed.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let id = parsed.get("id")?;
    let params = parsed.get("params")?;
    let name = params.get("name").and_then(Value::as_str)?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() && !args.is_null() {
        return None;
    }
    if name == "batch" {
        return try_worktree_batch(state, session, id, &args, route, canonical_db);
    }
    if !is_index_scope_tool(name) || !session_can_call(session, name) {
        return None;
    }
    match state
        .worktree_index
        .run_tool(route, canonical_db, name, &args)
    {
        crate::worktree_index::BranchCallResult::Served {
            result: Ok(mut payload),
            pending_after,
            delta,
            info,
            ..
        } => {
            if let Some(pd) = &pending_after {
                crate::worktree_delta::flag_stale_payload(&mut payload, pd, true);
            }
            if name == "get_index_health" {
                if let (Some(delta), Some(obj)) = (delta.as_ref(), payload.as_object_mut()) {
                    obj.insert(
                        "worktree".into(),
                        crate::worktree_delta::summarize_worktree_delta(
                            delta,
                            crate::worktree_delta::WORKTREE_DELTA_SUMMARY_LIMIT,
                            Some(&info),
                        ),
                    );
                }
            }
            Some(tool_response_bytes(id, &payload, false))
        }
        crate::worktree_index::BranchCallResult::Served {
            result: Err(err), ..
        } => Some(tool_error_response_bytes(id, &err)),
        _ => None,
    }
}

/// Serve an all-index-scope `batch` from the branch copy, one gated sub-call
/// at a time (exactly like the canonical batch surface: preset-deferred tools
/// are dispatchable, `tools.exclude` stays a hard restriction).
fn try_worktree_batch(
    state: &Arc<State>,
    session: &Session,
    id: &Value,
    args: &Value,
    route: &crate::worktree_delta::WorktreeLink,
    canonical_db: &Path,
) -> Option<Vec<u8>> {
    let calls = args.get("calls").and_then(Value::as_array)?;
    if calls.is_empty() || calls.len() > 10 {
        return None;
    }
    for call in calls {
        let obj = call.as_object()?;
        let tool = obj.get("tool").and_then(Value::as_str)?;
        if tool.is_empty() || !is_index_scope_tool(tool) {
            return None;
        }
        match obj.get("args") {
            None | Some(Value::Null) | Some(Value::Object(_)) => {}
            Some(_) => return None,
        }
    }
    let excluded_flags: Vec<bool> = {
        let server = session.server.lock().unwrap_or_else(|e| e.into_inner());
        calls
            .iter()
            .map(|call| {
                call.get("tool")
                    .and_then(Value::as_str)
                    .is_some_and(|tool| server.is_tool_excluded(tool))
            })
            .collect()
    };
    let mut results: Vec<Value> = Vec::with_capacity(calls.len());
    for (call, excluded) in calls.iter().zip(excluded_flags) {
        let tool = call.get("tool").and_then(Value::as_str).unwrap_or("");
        if excluded {
            results.push(json!({
                "tool": tool,
                "error": format!("Tool \"{tool}\" is excluded by config")
            }));
            continue;
        }
        let call_args = match call.get("args") {
            Some(value @ Value::Object(_)) => value.clone(),
            _ => json!({}),
        };
        match state
            .worktree_index
            .run_tool(route, canonical_db, tool, &call_args)
        {
            crate::worktree_index::BranchCallResult::Served {
                result: Ok(mut payload),
                pending_after,
                delta,
                info,
                ..
            } => {
                if let Some(pd) = &pending_after {
                    crate::worktree_delta::flag_stale_payload(&mut payload, pd, true);
                }
                if tool == "get_index_health" {
                    if let (Some(delta), Some(obj)) = (delta.as_ref(), payload.as_object_mut()) {
                        obj.insert(
                            "worktree".into(),
                            crate::worktree_delta::summarize_worktree_delta(
                                delta,
                                crate::worktree_delta::WORKTREE_DELTA_SUMMARY_LIMIT,
                                Some(&info),
                            ),
                        );
                    }
                }
                // Match the normal MCP batch dispatcher: compact navigation
                // sub-results and drop per-call advisory metadata so a linked
                // worktree returns the same compact batch payload.
                let payload = trace_mcp::tools::navigation::compact_batch_payload(tool, payload);
                results.push(json!({"tool": tool, "result": payload}));
            }
            crate::worktree_index::BranchCallResult::Served {
                result: Err(err), ..
            } => {
                results.push(json!({"tool": tool, "error": err.to_string()}));
            }
            crate::worktree_index::BranchCallResult::UnknownTool => {
                results.push(json!({"tool": tool, "error": format!("Unknown tool: {tool}")}));
            }
            crate::worktree_index::BranchCallResult::NotReady => return None,
        }
    }
    let total = results.len();
    let payload = json!({"batch_results": results, "total": total});
    Some(tool_response_bytes(id, &payload, false))
}

/// Enrich a canonical-server tool response for a worktree session: mark delta
/// files `stale_on_branch` (+ `_warnings`) and describe the delta on
/// `get_index_health`.
fn enrich_canonical_response(
    state: &Arc<State>,
    parsed: &Value,
    route: &crate::worktree_delta::WorktreeLink,
    response_json: &mut Vec<u8>,
) {
    if parsed.get("method").and_then(Value::as_str) != Some("tools/call") {
        return;
    }
    let Some(params) = parsed.get("params") else {
        return;
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return;
    };
    let is_batch = name == "batch";
    if is_batch {
        let Some(calls) = params.pointer("/arguments/calls").and_then(Value::as_array) else {
            return;
        };
        if !calls.iter().any(|call| {
            call.get("tool")
                .and_then(Value::as_str)
                .is_some_and(is_index_scope_tool)
        }) {
            return;
        }
    } else if !is_index_scope_tool(name) {
        return;
    }
    let Ok(mut resp) = serde_json::from_slice::<Value>(response_json) else {
        return;
    };
    if resp
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return;
    }
    let Some(text) = resp
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let Ok(mut payload) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    if !payload.is_object() {
        return;
    }
    let Some(delta) = crate::worktree_delta::worktree_delta(route)
        .or_else(|| state.worktree_index.last_delta(route))
    else {
        return;
    };
    let branch_info = state.worktree_index.describe(route);
    let refused_delta_too_large =
        branch_info.as_ref().and_then(|i| i.last_error.as_deref()) == Some("delta_too_large");
    let refused_warning = refused_delta_too_large.then(|| {
        format!(
            "Worktree: branch index refused (delta_too_large: {} changed file(s) vs canonical {}). Serving canonical index from {} instead; update/reindex the canonical checkout or raise worktree_index.max_delta_files.",
            crate::worktree_delta::worktree_delta_size(&delta),
            &delta.canonical_head[..delta.canonical_head.len().min(9)],
            delta.canonical_root,
        )
    });
    if is_batch {
        if let Some(items) = payload
            .get_mut("batch_results")
            .and_then(Value::as_array_mut)
        {
            for item in items {
                let tool = item
                    .get("tool")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let Some(result) = item.get_mut("result") else {
                    continue;
                };
                if !is_index_scope_tool(&tool) || !result.is_object() {
                    continue;
                }
                if tool == "get_index_health"
                    || (tool == "get_project_map" && refused_delta_too_large)
                {
                    if let Some(obj) = result.as_object_mut() {
                        obj.insert(
                            "worktree".into(),
                            crate::worktree_delta::summarize_worktree_delta(
                                &delta,
                                crate::worktree_delta::WORKTREE_DELTA_SUMMARY_LIMIT,
                                branch_info.as_ref(),
                            ),
                        );
                    }
                    if let Some(warning) = &refused_warning {
                        crate::worktree_delta::push_warning(result, warning);
                    }
                }
                crate::worktree_delta::flag_stale_payload(result, &delta, false);
            }
        }
    } else {
        if name == "get_index_health" || (name == "get_project_map" && refused_delta_too_large) {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert(
                    "worktree".into(),
                    crate::worktree_delta::summarize_worktree_delta(
                        &delta,
                        crate::worktree_delta::WORKTREE_DELTA_SUMMARY_LIMIT,
                        branch_info.as_ref(),
                    ),
                );
            }
            if let Some(warning) = &refused_warning {
                crate::worktree_delta::push_warning(&mut payload, warning);
            }
        }
        crate::worktree_delta::flag_stale_payload(&mut payload, &delta, false);
    }
    let Ok(text) = serde_json::to_string(&payload) else {
        return;
    };
    if let Some(slot) = resp.pointer_mut("/result/content/0/text") {
        *slot = Value::String(text);
    }
    if let Ok(bytes) = serde_json::to_vec(&resp) {
        *response_json = bytes;
    }
}

fn handle_mcp_get(state: &Arc<State>, request: &HttpRequest, writer: &mut TcpStream) {
    let session_id = request
        .header("mcp-session-id")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(session_id) = session_id else {
        let _ = http::write_response(writer, &session_expired_response());
        return;
    };
    let Some(session) = state.session_get(session_id) else {
        let _ = http::write_response(writer, &session_not_found_response());
        return;
    };
    session.touch();
    // Don't keep the session (and its Server/Store) pinned for the lifetime of
    // the SSE stream: a DELETE/sweep should be able to reclaim it while the
    // stream drains and observes shutdown. The small notifier (pending queue +
    // wake pipe) is shared so queued notifications still reach this stream.
    let notifier = Arc::clone(&session.notifier);
    drop(session);
    if !request.accepts_event_stream() {
        let mut response = HttpResponse::json(
            406,
            &json!({
                "jsonrpc": "2.0",
                "error": {
                    "code": -32000,
                    "message": "Not Acceptable: Client must accept text/event-stream",
                },
                "id": null,
            }),
        );
        response.set_header("Accept", "text/event-stream");
        let _ = http::write_response(writer, &response);
        return;
    }
    let stream = match writer.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let mut sse = match SseStream::start(stream, &[]) {
        Ok(sse) => sse,
        Err(_) => return,
    };
    if sse
        .send_comment(&format!("trace-mcp streamable-http session {session_id}"))
        .is_err()
    {
        sse.finish();
        return;
    }
    let ping_interval = state.config.sse_ping_interval;
    let mut next_ping = Instant::now() + ping_interval;
    let global_wake = state.wake_fd();
    let session_wake = notifier.fd();
    let mut clean_exit = false;
    loop {
        if state.shutting_down() || sse.peer_closed() || state.session_get(session_id).is_none() {
            clean_exit = true;
            break;
        }
        // Drain server-initiated notifications queued for this session
        // (`notifications/tools/list_changed` after `load_tools`) as standard
        // `event: message` frames on the standalone SSE stream.
        notifier.drain();
        for notification in notifier.take() {
            if let Ok(json) = serde_json::to_vec(&notification) {
                if sse.send_chunk(&http::sse_message_frame(&json)).is_err() {
                    break;
                }
            }
        }
        if Instant::now() >= next_ping {
            if sse.send_comment("ping").is_err() {
                break;
            }
            next_ping = Instant::now() + ping_interval;
        }
        let wait = next_ping.saturating_duration_since(Instant::now());
        let wait_ms = wait.as_millis().min(i32::MAX as u128) as i32;
        let mut wake_fds = Vec::with_capacity(2);
        if let Some(fd) = global_wake {
            wake_fds.push(fd);
        }
        if let Some(fd) = session_wake {
            wake_fds.push(fd);
        }
        if sse.poll_socket_or_wakes(&wake_fds, wait_ms) && !sse.peer_closed() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if clean_exit {
        sse.finish();
    }
}

fn handle_mcp_delete(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let session_id = request
        .header("mcp-session-id")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(session_id) = session_id else {
        return session_expired_response();
    };
    if state.close_session(session_id, true).is_some() {
        HttpResponse::empty(200)
    } else {
        session_not_found_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::assert_contract_matches;

    fn args<'a>(
        query: Option<&'a str>,
        header: Option<&'a str>,
        body: Option<&'a Value>,
        projects: &'a [String],
        clients: &'a [TrackedClient],
        data_dir: &'a Path,
    ) -> ResolveProjectArgs<'a> {
        ResolveProjectArgs {
            query_project: query,
            header_project: header,
            body,
            projects,
            tracked_clients: clients,
            data_dir,
            allow_test_roots: false,
        }
    }

    #[test]
    fn resolution_precedence_and_errors() {
        let projects = vec!["/work/a".to_string(), "/work/b".to_string()];
        let clients = vec![TrackedClient {
            name: Some("ide".into()),
            project: "/work/b".into(),
        }];
        let data = Path::new("/data/trace");
        let init_body = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "clientInfo": { "name": "ide" }, "_meta": { "traceMcp/projectRoot": "/work/a" } }
        });

        // Query beats header/meta.
        let r = resolve_project_for_mcp_request(args(
            Some("/work/a"),
            Some("/work/b"),
            Some(&init_body),
            &projects,
            &clients,
            data,
        ));
        assert!(
            matches!(r.kind, ResolutionKind::Resolved { ref project_root, via } if project_root == "/work/a" && via == ResolutionSource::Query)
        );

        // Header beats meta.
        let r = resolve_project_for_mcp_request(args(
            None,
            Some("/work/b"),
            Some(&init_body),
            &projects,
            &clients,
            data,
        ));
        assert!(
            matches!(r.kind, ResolutionKind::Resolved { ref project_root, via } if project_root == "/work/b" && via == ResolutionSource::Header)
        );

        // Meta beats tracked client.
        let r = resolve_project_for_mcp_request(args(
            None,
            None,
            Some(&init_body),
            &projects,
            &clients,
            data,
        ));
        assert!(
            matches!(r.kind, ResolutionKind::Resolved { ref project_root, via } if project_root == "/work/a" && via == ResolutionSource::Meta)
        );

        // Tracked client when no explicit hints.
        let init_no_meta = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "clientInfo": { "name": "ide" } }
        });
        let r = resolve_project_for_mcp_request(args(
            None,
            None,
            Some(&init_no_meta),
            &projects,
            &clients,
            data,
        ));
        assert!(
            matches!(r.kind, ResolutionKind::Resolved { ref project_root, via } if project_root == "/work/b" && via == ResolutionSource::TrackedClient)
        );

        // Ambiguous without hints.
        let r = resolve_project_for_mcp_request(args(None, None, None, &projects, &clients, data));
        assert!(matches!(r.kind, ResolutionKind::Ambiguous { .. }));

        // Single project fallback.
        let single = vec!["/work/only".to_string()];
        let r = resolve_project_for_mcp_request(args(None, None, None, &single, &[], data));
        assert!(
            matches!(r.kind, ResolutionKind::Resolved { ref project_root, via } if project_root == "/work/only" && via == ResolutionSource::SingleProject)
        );

        // No projects.
        let r = resolve_project_for_mcp_request(args(None, None, None, &[], &[], data));
        assert!(matches!(r.kind, ResolutionKind::NoProjects));

        // Dangerous hints are dropped and recorded.
        let r = resolve_project_for_mcp_request(args(
            Some("/"),
            Some("/work/b"),
            None,
            &projects,
            &clients,
            data,
        ));
        assert!(
            matches!(r.kind, ResolutionKind::Resolved { ref project_root, via } if project_root == "/work/b" && via == ResolutionSource::Header)
        );
        let dropped = r.ignored_dangerous_hint.unwrap();
        assert_eq!(dropped.project_root, "/");
        assert_eq!(dropped.reason, "filesystem root");
        assert_eq!(dropped.via, ResolutionSource::Query);

        // Dangerous hint with nothing to fall back to → 404 naming the root.
        let r = resolve_project_for_mcp_request(args(Some("/"), None, None, &[], &[], data));
        let (status, body) = build_resolution_failure_error(&r, json!(3));
        assert_eq!(status, 404);
        assert_eq!(body["error"]["code"], -32002);
        assert_eq!(body["error"]["data"]["reason"], "dangerous_root");
        assert_eq!(body["error"]["data"]["projectRoot"], "/");
        assert_eq!(body["id"], 3);
    }

    #[test]
    fn resolution_error_envelopes_match_contract_snapshot() {
        let data = Path::new("/data/trace");
        let ambiguous = resolve_project_for_mcp_request(args(
            None,
            None,
            None,
            &["/work/a".to_string(), "/work/b".to_string()],
            &[],
            data,
        ));
        let ambiguous_err = build_ambiguous_project_error(
            &["/work/a".to_string(), "/work/b".to_string()],
            json!(7),
        );
        let no_projects = build_no_projects_error(json!(2));
        let folder_missing =
            build_project_not_found_error("/work/gone", true, None, false, json!("req-1"));
        let dangerous_hint = {
            let r = resolve_project_for_mcp_request(args(Some("/"), None, None, &[], &[], data));
            let (status, body) = build_resolution_failure_error(&r, json!(4));
            assert_eq!(status, 404);
            body
        };
        let no_markers = build_project_not_found_error("/work/plain", false, None, false, json!(5));
        let auto_failed =
            build_project_not_found_error("/work/broken", false, None, true, json!(6));
        let snapshot = json!({
            "no_projects": no_projects,
            "ambiguous": ambiguous_err,
            "folder_missing": folder_missing,
            "dangerous_hint": dangerous_hint,
            "no_project_markers": no_markers,
            "auto_register_failed": auto_failed,
            "ambiguous_resolution_status": build_resolution_failure_error(&ambiguous, json!(7)).0,
        });
        assert_contract_matches("daemon_resolution_errors.json", &snapshot);
    }

    #[test]
    fn session_mode_hints_parse() {
        let query: Vec<(String, String)> = vec![
            ("surface".into(), "full".into()),
            ("preset".into(), "review".into()),
            ("worktree".into(), "/work/wt".into()),
        ];
        let modes = parse_session_modes(&query);
        assert!(modes.full_surface);
        assert_eq!(modes.preset.as_deref(), Some("review"));
        assert_eq!(modes.worktree.as_deref(), Some("/work/wt"));
        let empty = parse_session_modes(&[]);
        assert!(!empty.full_surface);
        assert!(empty.preset.is_none());
    }

    #[test]
    fn initialize_detection_and_client_name_extraction() {
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"cursor"}}});
        assert!(is_initialize_request(Some(&init)));
        assert_eq!(
            extract_initialize_client_name(&init).as_deref(),
            Some("cursor")
        );
        assert_eq!(extract_rpc_id(Some(&init)), json!(1));
        let notify = json!({"jsonrpc":"2.0","method":"initialize","params":{}});
        assert!(!is_initialize_request(Some(&notify)));
        assert_eq!(extract_rpc_id(Some(&notify)), Value::Null);
        assert_eq!(extract_meta_project_root(&init), None);
    }
}
