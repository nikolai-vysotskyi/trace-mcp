// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! REST + SSE route handlers for the daemon MVP contract.
//!
//! Implemented P0 surface (see `docs/rust-daemon.md`):
//! `GET /health`, `GET /debug/memory`, `GET/POST/DELETE /api/projects`,
//! `POST /api/projects/reindex`, `POST /api/projects/reindex-file`,
//! `GET/POST/PATCH/DELETE /api/clients`, `GET /api/events` (SSE).
//! Every other route is documented as post-MVP and answered with an empty 404
//! like the TS daemon's unmatched-route fallthrough.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Map, Value};

use trace_core::{normalize_abs, project_hash, project_name};
use trace_index::{index_paths, index_repository};

use crate::daemon::{project_status_event, ClientEntry, ProjectRuntime, ProjectStatus, State};
use crate::http::{self, HttpRequest, HttpResponse, SseStream};
use crate::locks::{
    acquire_lock, db_family_paths, has_live_holder_or_unknown, remove_holders_dir, try_unlink,
};
use crate::time::iso8601_now;

/// Dispatch a non-`/mcp` request to the REST/SSE handlers.
pub(crate) fn route(state: &Arc<State>, request: HttpRequest, writer: &mut TcpStream) {
    if let Some(response) = crate::api_projects_extra::route(state, &request) {
        let _ = http::write_response(writer, &response);
        return;
    }
    let response = match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/health") => Some(handle_health(state)),
        ("GET", "/debug/memory") => Some(handle_debug_memory(state)),
        ("GET", "/api/projects") => Some(handle_list_projects(state)),
        ("POST", "/api/projects") => Some(handle_add_project(state, &request)),
        ("DELETE", "/api/projects") => {
            handle_remove_project(state, &request, writer);
            return;
        }
        ("POST", "/api/projects/reindex") => Some(handle_reindex(state, &request)),
        ("POST", "/api/projects/raise-limit") => Some(handle_raise_limit(state, &request)),
        ("POST", "/api/projects/reindex-file") => Some(handle_reindex_file(state, &request)),
        ("GET" | "DELETE", "/api/projects/worktree") => Some(handle_worktree(state, &request)),
        ("GET", "/api/clients") => Some(handle_list_clients(state)),
        ("POST", "/api/clients") => Some(handle_register_client(state, &request)),
        ("PATCH", "/api/clients") => Some(handle_update_client(state, &request)),
        ("DELETE", "/api/clients") => Some(handle_delete_client(state, &request)),
        ("GET", "/api/events") => {
            handle_events(state, writer);
            return;
        }
        _ if crate::api_ai::route_if_match(state, &request, writer) => return,
        _ => crate::api_memory::dispatch(state, &request)
            .or_else(|| crate::api_analysis::dispatch(state, &request))
            .or_else(|| crate::api_core::route(state, &request)),
    };
    let response = response.unwrap_or_else(|| HttpResponse::empty(404));
    let _ = http::write_response(writer, &response);
}

// ── /api/projects/worktree ───────────────────────────────────────────────

fn handle_worktree(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    use crate::worktree_delta::{resolve_worktree_link, summarize_worktree_delta, worktree_delta};
    let project = request
        .query_param("project")
        .filter(|value| !value.is_empty());
    if request.method == "DELETE" {
        let Some(worktree_root) = project.filter(|value| Path::new(value).is_absolute()) else {
            return HttpResponse::json(
                400,
                &json!({"error": "Missing or relative ?project= query param"}),
            );
        };
        let dropped = state.worktree_index.drop_worktree(worktree_root);
        return HttpResponse::json(200, &json!({"dropped": dropped}));
    }
    let Some(worktree_root) = project else {
        return HttpResponse::json(400, &json!({"error": "Missing ?project= query param"}));
    };
    let Some(link) = resolve_worktree_link(worktree_root, None) else {
        return HttpResponse::json(200, &json!({"is_linked_worktree": false}));
    };
    let registered = state.runtime_by_root(&link.canonical_root).is_some()
        || state.registry.root_for(&link.canonical_root).is_some()
        || state.registry.contains(&link.canonical_root);
    if !registered {
        let name = basename(&link.canonical_root);
        return HttpResponse::json(
            404,
            &json!({
                "error": format!(
                    "Canonical checkout \"{name}\" isn't registered with this daemon."
                )
            }),
        );
    }
    let Some(delta) = worktree_delta(&link) else {
        return HttpResponse::json(
            503,
            &json!({"error": "git could not compute the worktree delta"}),
        );
    };
    let info = state.worktree_index.describe(&link);
    HttpResponse::json(
        200,
        &summarize_worktree_delta(
            &delta,
            crate::worktree_delta::WORKTREE_DELTA_SUMMARY_LIMIT,
            info.as_ref(),
        ),
    )
}

fn basename(root: &str) -> String {
    Path::new(root)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| root.to_string())
}

// ── /health ──────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct HealthProject<'a> {
    root: &'a str,
    status: &'static str,
    resident: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

#[derive(Serialize)]
struct StartupProgress {
    #[serde(rename = "projectsReady")]
    projects_ready: usize,
    #[serde(rename = "projectsTotal")]
    projects_total: usize,
}

#[derive(Serialize)]
struct HealthPayload<'a> {
    status: &'static str,
    transport: &'static str,
    version: &'static str,
    #[serde(rename = "dataDir")]
    data_dir: &'a str,
    uptime: u64,
    pid: u32,
    projects: Vec<HealthProject<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<StartupProgress>,
}

fn handle_debug_memory(state: &Arc<State>) -> HttpResponse {
    HttpResponse::json_serialize(200, &state.debug_memory_report())
}

fn handle_health(state: &Arc<State>) -> HttpResponse {
    let runtimes = state.runtime_snapshot();
    let registry_roots = state.registry.roots();
    let mut projects: Vec<HealthProject<'_>> = Vec::with_capacity(runtimes.len());
    let loaded_roots: HashSet<&str> = runtimes.iter().map(|rt| rt.root.as_str()).collect();
    for rt in &runtimes {
        let status = rt.status();
        let status_str = if Path::new(&rt.root).exists() {
            status.as_str()
        } else {
            // TRA-1715: never advertise a live status for a vanished root.
            "missing"
        };
        projects.push(HealthProject {
            root: rt.root.as_str(),
            status: status_str,
            resident: true,
            error: status.error().map(str::to_owned),
            warning: rt.warning(),
        });
    }
    for entry_root in &registry_roots {
        if !loaded_roots.contains(entry_root.as_str()) {
            if let Some(reason) = state.auto_load_block_reason(entry_root) {
                projects.push(HealthProject {
                    root: entry_root.as_str(),
                    status: "error",
                    resident: false,
                    error: Some(reason),
                    warning: None,
                });
            } else {
                projects.push(HealthProject {
                    root: entry_root.as_str(),
                    status: "unloaded",
                    resident: false,
                    error: None,
                    warning: None,
                });
            }
        }
    }
    let startup_complete = state
        .startup_complete
        .load(std::sync::atomic::Ordering::SeqCst);
    let progress = if startup_complete {
        None
    } else {
        let ready = projects
            .iter()
            .filter(|project| project.status == "ready")
            .count();
        Some(StartupProgress {
            projects_ready: ready,
            projects_total: projects.len(),
        })
    };
    let data_dir = state.config.data_dir.to_string_lossy();
    let payload = HealthPayload {
        status: if startup_complete { "ok" } else { "starting" },
        transport: "http",
        version: env!("CARGO_PKG_VERSION"),
        data_dir: &data_dir,
        uptime: state.started_at.elapsed().as_secs(),
        pid: std::process::id(),
        projects,
        phase: if startup_complete {
            None
        } else {
            Some("startup_index")
        },
        progress,
    };
    HttpResponse::json_serialize(200, &payload)
}

// ── /api/projects ────────────────────────────────────────────────────────

#[derive(Serialize)]
struct ProjectEntry<'a> {
    root: &'a str,
    status: &'static str,
    resident: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

#[derive(Serialize)]
struct ProjectsPayload<'a> {
    projects: Vec<ProjectEntry<'a>>,
}

/// Throttle for list-triggered missing-root sweeps (startup always runs one).
const LIST_MISSING_PRUNE_DEBOUNCE_MS: u64 = 5_000;

fn handle_list_projects(state: &Arc<State>) -> HttpResponse {
    // Missing-root auto-prune: drop registry rows whose folder was deleted
    // (including multi-level missing worktree containers) before building the
    // list. Throttled so a polling dashboard does not re-scan on every request.
    let pruned = state.prune_missing_projects(LIST_MISSING_PRUNE_DEBOUNCE_MS);
    if !pruned.is_empty() {
        eprintln!(
            "trace-daemon: pruned {} project(s) whose folders no longer exist",
            pruned.len()
        );
    }
    let runtimes = state.runtime_snapshot();
    let mut resident: HashMap<&str, (&'static str, Option<String>, Option<String>)> =
        HashMap::with_capacity(runtimes.len());
    for rt in &runtimes {
        let status = rt.status();
        resident.insert(
            rt.root.as_str(),
            (
                status.as_str(),
                status.error().map(str::to_owned),
                rt.warning(),
            ),
        );
    }
    let registry_roots = state.registry.roots();
    let mut projects: Vec<ProjectEntry<'_>> =
        Vec::with_capacity(registry_roots.len() + runtimes.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(registry_roots.len());
    for entry_root in &registry_roots {
        let root = entry_root.as_str();
        seen.insert(root);
        if let Some((status, error, warning)) = resident.get(root) {
            projects.push(ProjectEntry {
                root,
                status,
                resident: true,
                error: error.clone(),
                warning: warning.clone(),
            });
        } else if let Some(reason) = state.auto_load_block_reason(root) {
            projects.push(ProjectEntry {
                root,
                status: "error",
                resident: false,
                error: Some(reason),
                warning: None,
            });
        } else {
            // TRA-1052: registered-but-unloaded reports index-readiness (`ready`).
            projects.push(ProjectEntry {
                root,
                status: "ready",
                resident: false,
                error: None,
                warning: None,
            });
        }
    }
    for rt in &runtimes {
        if seen.contains(rt.root.as_str()) {
            continue;
        }
        let Some((status, error, warning)) = resident.get(rt.root.as_str()) else {
            continue;
        };
        projects.push(ProjectEntry {
            root: rt.root.as_str(),
            status,
            resident: true,
            error: error.clone(),
            warning: warning.clone(),
        });
    }
    HttpResponse::json_serialize(200, &ProjectsPayload { projects })
}

fn handle_add_project(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(err) => {
            return HttpResponse::json(400, &json!({"error": format!("invalid JSON body: {err}")}))
        }
    };
    let raw_root = body
        .get("root")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|root| !root.is_empty());
    let Some(raw_root) = raw_root else {
        return HttpResponse::json(400, &json!({"error": "Invalid or missing root path"}));
    };
    let abs = normalize_abs(Path::new(raw_root));
    if !abs.exists() {
        return HttpResponse::json(400, &json!({"error": "Invalid or missing root path"}));
    }
    let abs_root = abs.to_string_lossy().into_owned();
    if let Some(reason) = state.dangerous_root_reason(&abs_root) {
        return HttpResponse::json(
            400,
            &json!({
                "error": format!(
                    "Refusing to register \"{abs_root}\" as a project: {reason}. \
                     Configure a \"cwd\" on the MCP server entry pointing at a specific source directory."
                )
            }),
        );
    }
    if state.is_project_deleting(&abs_root) {
        return retry_response(
            503,
            json!({"error": "project is stopping", "retryAfterSec": 5}),
            5,
        );
    }

    // Subdirectory of a registered project → route to the parent.
    if let Some(ancestor) = state.registry.resolve_ancestor_root(&abs_root) {
        if ancestor != abs_root {
            if state.is_project_deleting(&ancestor) {
                return retry_response(
                    503,
                    json!({"error": "project is stopping", "retryAfterSec": 5}),
                    5,
                );
            }
            if state.runtime_by_root(&ancestor).is_none() {
                let _ = state.load_project(&ancestor);
            }
            return HttpResponse::json(
                200,
                &json!({
                    "status": "using_parent",
                    "project": ancestor,
                    "requested": abs_root,
                }),
            );
        }
    }

    let was_registered = state.registry.contains(&abs_root);
    // Explicit add/re-add is the documented escape hatch from a quarantine
    // (oversized or heap-pressure cooldown); the load below re-applies the
    // limit preflight and quarantines again if the root is still too large.
    state.quarantine.clear(&abs_root);
    if !was_registered {
        // GH#1371 / TRA-1881: `auto_register.mode: "never"` (or `"ask"`)
        // refuses *new* implicit registrations with an honest 403 instead of a
        // cold index. Already-registered roots (and the ancestor path above)
        // still resolve — this only blocks creating fresh rows.
        let auto_mode = crate::config::auto_register_mode(&state.config.data_dir);
        if auto_mode.disables_implicit() {
            return HttpResponse::json(
                403,
                &json!({
                    "error": format!(
                        "Auto-registration is disabled (auto_register.mode: \"{}\"). \
                         Register \"{}\" deliberately with `trace-mcp add` to index it.",
                        auto_mode.as_str(),
                        abs_root
                    )
                }),
            );
        }
        // Preflight BEFORE persisting anything: an oversized root must never
        // get a `.config.json` section or registry row that would re-seed it on
        // every boot. Deterministically quarantine and return an error instead.
        match state.preflight_limit_breach(&abs_root, None) {
            Ok(Some(breach)) => {
                let message = breach.message();
                eprintln!("trace-daemon: refusing to add oversized project {abs_root}: {message}");
                state.quarantine.quarantine(
                    &abs_root,
                    crate::quarantine::QuarantineReason::Oversized,
                    &message,
                );
                return HttpResponse::json(
                    422,
                    &json!({
                        "error": format!("Refusing to add oversized project \"{abs_root}\": {message}"),
                        "quarantined": true,
                    }),
                );
            }
            Ok(None) => {}
            Err(err) => {
                return HttpResponse::json(
                    400,
                    &json!({"error": format!("Failed to add project: {err}")}),
                );
            }
        }
        // TS `manager.addProject()` -> `setupProject()` detects the stack and
        // writes `projects[<abs>]` before registering a fresh root.
        if let Err(err) =
            crate::daemon::save_project_config_for_root(&state.config.data_dir, &abs_root)
        {
            return HttpResponse::json(
                500,
                &json!({"error": format!("Failed to add project: {err}")}),
            );
        }
    }
    let db_path = state.default_db_path(&abs_root);
    let entry = match state
        .registry
        .register(&abs_root, db_path.to_string_lossy().as_ref())
    {
        Ok(entry) => entry,
        Err(err) => {
            return HttpResponse::json(
                500,
                &json!({"error": format!("Failed to add project: {err}")}),
            )
        }
    };
    let existed = state.runtime_by_root(&entry.root).is_some();
    if existed {
        state.broadcast_project_status(&entry.root, "indexing", None);
    }
    let runtime = state.load_project(&entry.root);
    if existed {
        let status = runtime.status();
        state.broadcast_project_status(&entry.root, status.as_str(), status.error());
    }
    state.poke_activity(Some(&runtime.root));
    HttpResponse::json(
        201,
        &json!({
            "status": "added",
            "project": runtime.root,
        }),
    )
}

fn handle_remove_project(state: &Arc<State>, request: &HttpRequest, writer: &mut TcpStream) {
    let Some(raw_project) = request
        .query_param("project")
        .map(str::trim)
        .filter(|project| !project.is_empty())
    else {
        let resp = HttpResponse::json(400, &json!({"error": "Missing ?project= query param"}));
        let _ = http::write_response(writer, &resp);
        return;
    };

    let runtime = state.runtime_by_root(raw_project);
    let mut effective = normalize_abs(Path::new(raw_project))
        .to_string_lossy()
        .into_owned();
    if let Some(rt) = &runtime {
        effective = rt.root.clone();
    } else if let Some(entry_root) = state.registry.root_for(raw_project) {
        effective = entry_root;
    }
    let db_path = runtime
        .as_ref()
        .map(|rt| rt.db_path.clone())
        .or_else(|| state.registry.db_path_for(&effective))
        .unwrap_or_else(|| state.default_db_path(&effective));

    // Tombstone the root for the whole deletion (including the response write):
    // new registrations/loads for it answer 503 instead of racing cleanup.
    let _deleting = state.begin_project_delete(&effective);

    // Cooperatively abort any in-flight walk/index/reindex for this root so it
    // releases the reindex gate promptly instead of waiting out the drain
    // timeout (removal must work while the project is busy indexing).
    if let Some(rt) = &runtime {
        rt.cancel.cancel();
    }

    // Drain in-flight load/reindex (bounded by config) before touching
    // artifacts. A timeout means a writer may still be using the DB: answer
    // 503 and leave the project/DB untouched rather than deleting underneath it.
    let _gate_guard = if let Some(rt) = &runtime {
        let deadline = Instant::now() + state.config.reindex_drain_timeout;
        let mut guard = None;
        loop {
            match rt.reindex_gate.try_lock() {
                Ok(acquired) => {
                    guard = Some(acquired);
                    break;
                }
                Err(std::sync::TryLockError::Poisoned(poison)) => {
                    guard = Some(poison.into_inner());
                    break;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        let Some(guard) = guard else {
            // Deletion was abandoned (503); the project keeps running, so
            // restore its runtime for later reindex/watch work.
            if let Some(rt) = &runtime {
                rt.cancel.reset();
            }
            let resp = retry_response(
                503,
                json!({
                    "error": "project is busy — reindex in progress",
                    "retryAfterSec": 5,
                }),
                5,
            );
            let _ = http::write_response(writer, &resp);
            return;
        };
        Some(guard)
    } else {
        None
    };
    if let Some(rt) = &runtime {
        // Stop the old runtime from handing out Ready sessions while deleting;
        // keep it in the resident map until cleanup finishes so no replacement
        // runtime can be created in parallel.
        rt.set_status(ProjectStatus::Error("project is being removed".into()));
        rt.release_holder();
    }

    // Tear down sessions and clients bound to this project.
    teardown_project_sessions_clients(state, &effective);
    // Drop watcher / sentinel / throttle / queue bookkeeping for the root.
    state.forget_project_runtime_state(&effective);

    let shared_with_sibling = state.registry.db_shared_with_sibling(&db_path, &effective);
    let held_by_other = has_live_holder_or_unknown(&db_path, Some(&effective));
    state.registry.unregister(&effective);
    // Removing a quarantined root is one of the documented release paths in
    // the error message — drop its quarantine entry too, otherwise a later MCP
    // connect from that directory stays stuck on -32002 indefinitely.
    state.quarantine.clear(&effective);
    // Removal must stick across restarts: drop the `.config.json` section too
    // (not just registry.json), otherwise the persisted model still claims it.
    if let Err(err) =
        crate::daemon::remove_project_config_for_root(&state.config.data_dir, &effective)
    {
        eprintln!("trace-daemon: failed to remove project config section for {effective}: {err}");
    }
    let artifacts = remove_project_artifacts(
        &state.config.data_dir,
        &effective,
        &db_path,
        shared_with_sibling || held_by_other,
    );
    if let Some(rt) = &runtime {
        state.remove_runtime_if_current(&effective, rt);
    }
    // Recheck for any replacement runtime that raced in before unregistering;
    // gate and remove it (or answer 503) before returning `removed`.
    teardown_project_sessions_clients(state, &effective);
    let cleanup_ok = cleanup_replacement_runtimes(state, &effective, &db_path);
    // Analysis responses, observer connections, coverage/full-stats bodies and
    // dashboard rows outlive a single request; drop the removed root's entries
    // now that its runtime and store files are gone.
    crate::api_analysis::clear_project_analysis_caches(&effective, &db_path);
    crate::api_core::remove_dashboard_project(state, &effective);
    if !cleanup_ok {
        let resp = retry_response(
            503,
            json!({"error": "project is stopping", "retryAfterSec": 5}),
            5,
        );
        let _ = http::write_response(writer, &resp);
        return;
    }
    state.poke_activity(None);
    state
        .events
        .broadcast(&project_status_event(&effective, "removed", None, None));

    let resp = HttpResponse::json(
        200,
        &json!({
            "status": "removed",
            "project": effective,
            "deletedFiles": artifacts.deleted.len(),
            "keptFiles": artifacts.kept.len(),
            "kept": artifacts.kept,
            "freedBytes": artifacts.freed_bytes,
            // Topology/decision stores are post-MVP; report the documented zero shape.
            "topology": { "subprojects": 0, "services": 0 },
            "decisions": { "decisions": 0, "chunks": 0, "clusters": 0, "memos": 0 },
            "failures": artifacts.failures,
            "watcherUnsubscribed": true,
        }),
    );
    // Write while the tombstone is still held, then let the guard clear it.
    let _ = http::write_response(writer, &resp);
}

/// Remove one missing root from the registry plus its runtime, config section
/// and index artifacts — the startup/list sweep counterpart to
/// `DELETE /api/projects`. Returns false when the row was already gone or an
/// in-flight reindex could not be drained (retried on the next sweep).
pub(crate) fn prune_registered_project(state: &Arc<State>, effective: &str) -> bool {
    let runtime = state.runtime_by_root(effective);
    let db_path = runtime
        .as_ref()
        .map(|rt| rt.db_path.clone())
        .or_else(|| state.registry.db_path_for(effective))
        .unwrap_or_else(|| state.default_db_path(effective));

    let _deleting = state.begin_project_delete(effective);

    if let Some(rt) = &runtime {
        rt.cancel.cancel();
    }

    let _gate_guard = if let Some(rt) = &runtime {
        let deadline = Instant::now() + state.config.reindex_drain_timeout;
        let mut acquired = None;
        loop {
            match rt.reindex_gate.try_lock() {
                Ok(guard) => {
                    acquired = Some(guard);
                    break;
                }
                Err(std::sync::TryLockError::Poisoned(poison)) => {
                    acquired = Some(poison.into_inner());
                    break;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        if acquired.is_none() {
            rt.cancel.reset();
            return false;
        }
        acquired
    } else {
        None
    };

    if let Some(rt) = &runtime {
        rt.set_status(ProjectStatus::Error("project is being removed".into()));
        rt.release_holder();
    }

    teardown_project_sessions_clients(state, effective);
    state.forget_project_runtime_state(effective);

    let shared_with_sibling = state.registry.db_shared_with_sibling(&db_path, effective);
    let held_by_other = has_live_holder_or_unknown(&db_path, Some(effective));
    let removed_row = state.registry.unregister(effective).is_some();
    state.quarantine.clear(effective);
    if let Err(err) =
        crate::daemon::remove_project_config_for_root(&state.config.data_dir, effective)
    {
        eprintln!("trace-daemon: failed to remove project config section for {effective}: {err}");
    }
    let _artifacts = remove_project_artifacts(
        &state.config.data_dir,
        effective,
        &db_path,
        shared_with_sibling || held_by_other,
    );
    if let Some(rt) = &runtime {
        state.remove_runtime_if_current(effective, rt);
    }
    teardown_project_sessions_clients(state, effective);
    let _ = cleanup_replacement_runtimes(state, effective, &db_path);
    crate::api_analysis::clear_project_analysis_caches(effective, &db_path);
    crate::api_core::remove_dashboard_project(state, effective);
    state.poke_activity(None);
    state
        .events
        .broadcast(&project_status_event(effective, "removed", None, None));
    removed_row
}

fn teardown_project_sessions_clients(state: &Arc<State>, effective: &str) {
    let session_ids: Vec<String> = state
        .sessions_snapshot()
        .into_iter()
        .filter(|session| session.project_root == effective)
        .map(|session| session.id.clone())
        .collect();
    for session_id in session_ids {
        state.close_session(&session_id, true);
    }
    let orphan_clients: Vec<ClientEntry> = state
        .clients_list()
        .into_iter()
        .filter(|client| client.project == effective)
        .collect();
    for client in orphan_clients {
        state.clients_remove(&client.id);
        state.events.broadcast(&json!({
            "type": "client_disconnect",
            "clientId": client.id,
            "project": effective,
        }));
    }
}

/// Gate and remove any replacement runtime that raced in for a root being
/// deleted; returns `false` when one is actively busy (caller answers 503).
fn cleanup_replacement_runtimes(state: &Arc<State>, effective: &str, db_path: &Path) -> bool {
    for _ in 0..3 {
        let Some(replacement) = state.runtime_by_root(effective) else {
            return true;
        };
        replacement.cancel.cancel();
        let _guard = match replacement.reindex_gate.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poison)) => poison.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return false,
        };
        replacement.set_status(ProjectStatus::Error("project is being removed".into()));
        replacement.release_holder();
        teardown_project_sessions_clients(state, effective);
        state.registry.unregister(effective);
        state.quarantine.clear(effective);
        let _ = crate::daemon::remove_project_config_for_root(&state.config.data_dir, effective);
        let shared_with_sibling = state.registry.db_shared_with_sibling(db_path, effective);
        let held_by_other = has_live_holder_or_unknown(db_path, Some(effective));
        let _ = remove_project_artifacts(
            &state.config.data_dir,
            effective,
            db_path,
            shared_with_sibling || held_by_other,
        );
        let _ = state.remove_runtime_if_current(effective, &replacement);
    }
    state.runtime_by_root(effective).is_none()
}

struct ArtifactSummary {
    deleted: Vec<String>,
    kept: Vec<String>,
    freed_bytes: u64,
    failures: Vec<Value>,
}

fn strip_db_sidecar(name: &str) -> &str {
    for suffix in ["-wal", "-shm", "-journal"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped;
        }
    }
    name
}

fn db_name_hash(db_path: &Path, effective_root: &str) -> (String, String) {
    if let Some(file_name) = db_path.file_name().and_then(|name| name.to_str()) {
        if let Some(stem) = file_name.strip_suffix(".db") {
            if stem.len() > 13 && stem.is_char_boundary(stem.len() - 13) {
                let split = stem.len() - 13;
                let hash = &stem[split + 1..];
                if stem.as_bytes()[split] == b'-'
                    && hash.len() == 12
                    && hash.chars().all(|c| c.is_ascii_hexdigit())
                {
                    return (stem[..split].to_string(), hash.to_string());
                }
            }
        }
    }
    (project_name(effective_root), project_hash(effective_root))
}

fn remove_project_artifacts(
    data_dir: &Path,
    effective_root: &str,
    db_path: &Path,
    keep_db: bool,
) -> ArtifactSummary {
    let mut summary = ArtifactSummary {
        deleted: Vec::new(),
        kept: Vec::new(),
        freed_bytes: 0,
        failures: Vec::new(),
    };

    if keep_db {
        for member in db_family_paths(db_path) {
            if member.exists() {
                summary.kept.push(member.to_string_lossy().into_owned());
            }
        }
    } else {
        for member in db_family_paths(db_path) {
            let outcome = try_unlink(&member);
            if outcome.deleted {
                summary.deleted.push(member.to_string_lossy().into_owned());
                summary.freed_bytes += outcome.bytes;
            }
            if let Some(error) = outcome.error {
                summary
                    .failures
                    .push(json!({"tier": "index_db", "error": error}));
            }
        }
        remove_holders_dir(db_path);
    }

    // Per-connection session DBs + daemon task-cache DBs are always reclaimed.
    let (name, hash) = db_name_hash(db_path, effective_root);
    let index_dir = data_dir.join("index");
    let session_prefix = format!("{name}-{hash}-session-");
    let task_prefix = "daemon-task-cache-";
    let task_suffix = format!("-{hash}.db");
    let mut seen: HashSet<PathBuf> = HashSet::new();
    if let Ok(entries) = fs::read_dir(&index_dir) {
        for entry in entries.flatten() {
            let Some(file_name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let stripped = strip_db_sidecar(&file_name);
            let is_session = stripped.starts_with(&session_prefix) && stripped.ends_with(".db");
            let is_task = stripped.starts_with(task_prefix) && stripped.ends_with(&task_suffix);
            if !is_session && !is_task {
                continue;
            }
            let base = index_dir.join(stripped);
            if !seen.insert(base.clone()) {
                continue;
            }
            for member in db_family_paths(&base) {
                let outcome = try_unlink(&member);
                if outcome.deleted {
                    summary.deleted.push(member.to_string_lossy().into_owned());
                    summary.freed_bytes += outcome.bytes;
                }
                if let Some(error) = outcome.error {
                    summary
                        .failures
                        .push(json!({"tier": "session_task_cache_db", "error": error}));
                }
            }
        }
    }
    summary
}

// ── reindex / reindex-file ───────────────────────────────────────────────

pub(crate) struct RestResolutionError {
    pub(crate) status: u16,
    pub(crate) reason: &'static str,
    pub(crate) message: String,
    pub(crate) retry_after: Option<u32>,
}

pub(crate) fn resolution_error_response(error: RestResolutionError) -> HttpResponse {
    let mut response = HttpResponse::json(
        error.status,
        &json!({"error": error.message, "reason": error.reason}),
    );
    if let Some(seconds) = error.retry_after {
        response.set_header("Retry-After", seconds.to_string());
    }
    response
}

fn retry_response(status: u16, payload: Value, retry_after_secs: u32) -> HttpResponse {
    let mut response = HttpResponse::json(status, &payload);
    response.set_header("Retry-After", retry_after_secs.to_string());
    response
}

pub(crate) fn resolve_project_for_rest(
    state: &Arc<State>,
    root: &str,
) -> Result<Arc<ProjectRuntime>, RestResolutionError> {
    if let Some(runtime) = state.runtime_by_root(root) {
        return Ok(runtime);
    }
    let Some(entry_root) = state.registry.root_for(root) else {
        return Err(RestResolutionError {
            status: 404,
            reason: "not_registered",
            message: format!(
                "\"{}\" isn't registered with this daemon. Add it from the app's project list.",
                basename(root)
            ),
            retry_after: None,
        });
    };
    if !Path::new(&entry_root).exists() {
        return Err(RestResolutionError {
            status: 404,
            reason: "folder_missing",
            message: format!(
                "\"{}\"'s folder no longer exists on disk. Remove it from the project list.",
                basename(&entry_root)
            ),
            retry_after: None,
        });
    }
    let load_root = entry_root.clone();
    state.spawn_bg(move |bg_state| {
        let _ = bg_state.load_project(&load_root);
    });
    Err(RestResolutionError {
        status: 503,
        reason: "loading",
        message: format!("Loading \"{}\"…", basename(&entry_root)),
        retry_after: Some(5),
    })
}

fn handle_reindex(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = request
        .query_param("project")
        .map(str::trim)
        .filter(|project| !project.is_empty())
    else {
        return HttpResponse::json(400, &json!({"error": "Missing ?project= query param"}));
    };
    // Explicit reindex clears an oversized / heap-pressure quarantine for the
    // resolved root; run_reindex_job re-applies the limit preflight and
    // re-quarantines if the tree is still oversized.
    let clear_root = state
        .runtime_by_root(project)
        .map(|runtime| runtime.root.clone())
        .or_else(|| state.registry.root_for(project))
        .unwrap_or_else(|| {
            normalize_abs(Path::new(project))
                .to_string_lossy()
                .into_owned()
        });
    if state.dangerous_root_reason(&clear_root).is_none() {
        state.quarantine.clear(&clear_root);
    }
    let runtime = match resolve_project_for_rest(state, project) {
        Ok(runtime) => runtime,
        Err(error) => return resolution_error_response(error),
    };
    start_reindex_job(state, &runtime)
}

/// Mark a resident runtime for a full reindex and spawn the background job.
fn start_reindex_job(state: &Arc<State>, runtime: &Arc<ProjectRuntime>) -> HttpResponse {
    if state.is_project_deleting(&runtime.root) {
        return retry_response(
            503,
            json!({"error": "project is stopping", "retryAfterSec": 5}),
            5,
        );
    }
    state.poke_activity(Some(&runtime.root));
    state.events.broadcast(&json!({
        "type": "reindex_started",
        "project": runtime.root,
        "pipeline": "index",
    }));
    let root = runtime.root.clone();
    let db_path = runtime.db_path.clone();
    state.spawn_bg(move |bg_state| run_reindex_job(bg_state, root, db_path));
    HttpResponse::json(
        202,
        &json!({
            "status": "reindex_started",
            "project": runtime.root,
        }),
    )
}

/// `POST /api/projects/raise-limit` — bump this project's per-project
/// `security.max_files` / `security.max_total_bytes` to the next rung, clear
/// any oversized quarantine, and reindex. Works on a resident project or a
/// registered idle-unloaded one (loaded fresh with the new config).
fn handle_raise_limit(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let project = request
        .query_param("project")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            serde_json::from_slice::<Value>(&request.body)
                .ok()
                .and_then(|body| {
                    body.get("project")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
        });
    let Some(project) = project else {
        return HttpResponse::json(
            400,
            &json!({"error": "Missing project (use ?project= or JSON {\"project\": \"...\"})"}),
        );
    };
    let root = state
        .runtime_by_root(&project)
        .map(|runtime| runtime.root.clone())
        .or_else(|| state.registry.root_for(&project))
        .unwrap_or_else(|| {
            normalize_abs(Path::new(&project))
                .to_string_lossy()
                .into_owned()
        });
    if let Some(reason) = state.dangerous_root_reason(&root) {
        return HttpResponse::json(
            400,
            &json!({"error": format!("Refusing to raise limits for \"{root}\": {reason}")}),
        );
    }
    let registered = state.registry.contains(&root) || state.runtime_by_root(&root).is_some();
    if !registered && !state.quarantine.contains(&root) {
        return HttpResponse::json(
            404,
            &json!({"error": format!("\"{}\" isn't registered with this daemon.", basename(&root))}),
        );
    }
    // Refuse before any persistent mutation (local/global config, quarantine
    // clear, registry registration): a DELETE that tombstoned this root may be
    // waiting on the reindex gate or cleanup, and raised limits must not leak
    // past an abandoned deletion.
    if state.is_project_deleting(&root) {
        return retry_response(
            503,
            json!({"error": "project is stopping", "retryAfterSec": 5}),
            5,
        );
    }
    let paths = trace_config::paths::Paths::with_home_and_user_home(
        state.config.data_dir.clone(),
        state.config.home_dir.clone(),
    );
    let config = match trace_config::config::load_config(&paths, Some(Path::new(&root))) {
        Ok(config) => config,
        Err(err) => {
            return HttpResponse::json(
                400,
                &json!({"error": format!("Failed to load project config: {err}")}),
            )
        }
    };
    let quarantine_message = state
        .quarantine
        .get(&root)
        .map(|entry| entry.message)
        .unwrap_or_default();
    let files_hit = quarantine_message
        .to_ascii_lowercase()
        .contains("max_files")
        || quarantine_message
            .to_ascii_lowercase()
            .contains("file count exceeds");
    let bytes_hit = quarantine_message
        .to_ascii_lowercase()
        .contains("max_total_bytes")
        || quarantine_message
            .to_ascii_lowercase()
            .contains("total-bytes cap")
        || quarantine_message
            .to_ascii_lowercase()
            .contains("repository size exceeds");
    let raise_files = files_hit || !bytes_hit;
    let raise_bytes = bytes_hit || !files_hit;
    let next_files = if raise_files {
        trace_config::config::raised_file_limit(config.security_max_files)
    } else {
        config.security_max_files
    };
    let next_bytes = if raise_bytes {
        trace_config::config::raised_byte_limit(config.security_max_total_bytes)
    } else {
        config.security_max_total_bytes
    };
    let mut patch = Map::new();
    if raise_files {
        patch.insert("max_files".to_string(), json!(next_files));
    }
    if raise_bytes {
        patch.insert("max_total_bytes".to_string(), json!(next_bytes));
    }
    if let Err(err) = trace_config::config::update_project_security(&paths, &root, &patch) {
        return HttpResponse::json(
            500,
            &json!({"error": format!("Failed to save project limits: {err}")}),
        );
    }
    if let Err(err) = trace_config::config::update_local_project_security_with_paths(
        &paths,
        Path::new(&root),
        &patch,
    ) {
        return HttpResponse::json(
            500,
            &json!({"error": format!("Failed to save local project limits: {err}")}),
        );
    }
    state.quarantine.clear(&root);
    // A quarantined root rejected on add (422) was deliberately not persisted
    // yet; now that its limit fits, create its config section and registry row
    // so the reindex below has a registered home.
    if !state.registry.contains(&root) && state.runtime_by_root(&root).is_none() {
        if let Err(err) = crate::daemon::save_project_config_for_root(&state.config.data_dir, &root)
        {
            return HttpResponse::json(
                500,
                &json!({"error": format!("Failed to add project: {err}")}),
            );
        }
        let db_path = state.default_db_path(&root);
        if let Err(err) = state
            .registry
            .register(&root, db_path.to_string_lossy().as_ref())
        {
            return HttpResponse::json(
                500,
                &json!({"error": format!("Failed to add project: {err}")}),
            );
        }
    }
    let limits = json!({
        "max_files": next_files,
        "max_total_bytes": next_bytes,
    });
    // Re-check after the config/quarantine/registry mutations and before
    // spawning: the tombstone may have been set concurrently, and this covers
    // the non-resident branch too (which loads/registers the project).
    if state.is_project_deleting(&root) {
        return retry_response(
            503,
            json!({"error": "project is stopping", "retryAfterSec": 5}),
            5,
        );
    }
    if let Some(runtime) = state.runtime_by_root(&root) {
        state.poke_activity(Some(&runtime.root));
        state.events.broadcast(&json!({
            "type": "reindex_started",
            "project": runtime.root,
            "pipeline": "index",
        }));
        let job_root = runtime.root.clone();
        let db_path = runtime.db_path.clone();
        state.spawn_bg(move |bg_state| run_reindex_job(bg_state, job_root, db_path));
    } else {
        let load_root = root.clone();
        state.spawn_bg(move |bg_state| {
            let _ = bg_state.load_project(&load_root);
        });
    }
    HttpResponse::json(
        202,
        &json!({
            "status": "reindex_started",
            "project": root,
            "limits": limits,
        }),
    )
}

fn run_reindex_job(state: Arc<State>, root: String, db_path: PathBuf) {
    let Some(runtime) = state.runtime_by_root(&root) else {
        return;
    };
    let _gate = runtime
        .reindex_gate
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if state.shutting_down() {
        return;
    }
    // Queued before the gate: the project may have been removed while waiting.
    if state.is_project_deleting(&root)
        || !state.runtime_is_current(&root, &runtime)
        || !(state.registry.contains(&root) || runtime.read_mostly)
    {
        state.events.broadcast(&json!({
            "type": "reindex_errored",
            "project": root,
            "pipeline": "index",
            "message": "project is no longer registered",
        }));
        return;
    }
    // An explicit reindex is a fresh run: clear any cancellation left over
    // from an abandoned removal attempt (the tombstone check above lets a
    // live delete keep its cancellation).
    runtime.cancel.reset();
    let lock_dir = state.config.data_dir.join("locks");
    let lock_name = format!("{}-reindex", project_hash(&root));
    let _lock = match acquire_lock(&lock_dir, &lock_name, "reindex") {
        Ok(lock) => lock,
        Err(err) => {
            state.events.broadcast(&json!({
                "type": "reindex_errored",
                "project": root,
                "pipeline": "index",
                "message": err.message,
            }));
            return;
        }
    };
    match state.preflight_limit_check(&root, Some(&runtime.cancel)) {
        Ok(check) => {
            if let Some(breach) = check.breach {
                let message = breach.message();
                eprintln!(
                    "trace-daemon: quarantining oversized project {root} on reindex: {message}"
                );
                state.quarantine.quarantine(
                    &root,
                    crate::quarantine::QuarantineReason::Oversized,
                    &message,
                );
                state.stop_project_watch(&root);
                runtime.set_warning(None);
                let status = format!("Project quarantined: {message}");
                runtime.set_status(ProjectStatus::Error(status.clone()));
                state.broadcast_project_status(&root, "error", Some(&status));
                state.events.broadcast(&json!({
                    "type": "reindex_errored",
                    "project": root,
                    "pipeline": "index",
                    "message": status,
                }));
                return;
            }
            if let Some(warning) = check.warning {
                eprintln!("trace-daemon: warning: {root}: {}", warning.message());
            }
            runtime.set_warning(check.warning.map(|w| w.message()));
        }
        Err(err) => {
            let message = err.to_string();
            runtime.set_status(ProjectStatus::Error(message.clone()));
            state.broadcast_project_status(&root, "error", Some(&message));
            state.events.broadcast(&json!({
                "type": "reindex_errored",
                "project": root,
                "pipeline": "index",
                "message": message,
            }));
            return;
        }
    }
    let baseline = state.capture_watch_baseline(&root);
    let (mut options, _limits) = state.index_options_for(&root, &db_path, true);
    options.cancel = Some(runtime.cancel.clone());
    match index_repository(&options) {
        Ok(report) => {
            state.registry.update_last_indexed(&root, &iso8601_now());
            if runtime.status() != ProjectStatus::Ready {
                runtime.set_status(ProjectStatus::Ready);
                state.broadcast_project_status(&root, "ready", None);
            }
            state.on_project_ready(&root, baseline);
            let summary = serde_json::to_value(&report).unwrap_or(Value::Null);
            state.events.broadcast(&json!({
                "type": "reindex_completed",
                "project": root,
                "pipeline": "index",
                "duration_ms": report.duration_ms,
                "summary": summary,
            }));
        }
        Err(err) => {
            state.events.broadcast(&json!({
                "type": "reindex_errored",
                "project": root,
                "pipeline": "index",
                "message": err.to_string(),
            }));
        }
    }
}

fn handle_reindex_file(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(err) => {
            return HttpResponse::json(400, &json!({"error": format!("invalid JSON body: {err}")}))
        }
    };
    let project = body
        .get("project")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(project) = project else {
        return HttpResponse::json(400, &json!({"error": "project is required"}));
    };
    let raw_path = body
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(raw_path) = raw_path else {
        return HttpResponse::json(400, &json!({"error": "path is required"}));
    };
    if state.is_project_deleting(project) {
        return retry_response(
            503,
            json!({"error": "project is stopping", "retryAfterSec": 5}),
            5,
        );
    }

    // A linked worktree that is not a project of its own: the edit belongs in
    // that worktree's branch index, never in the canonical DB (TRA-2032).
    if state.runtime_by_root(project).is_none() && state.registry.root_for(project).is_none() {
        if let Some(found) = crate::worktree_delta::find_linked_worktree(Path::new(project)) {
            let canonical_db = state
                .registry
                .db_path_for(&found.main_root)
                .unwrap_or_else(|| state.default_db_path(&found.main_root));
            match state
                .worktree_index
                .reindex_file(project, raw_path, &canonical_db)
            {
                crate::worktree_index::ReindexResult::NotOurs => {}
                crate::worktree_index::ReindexResult::Bad { status, error } => {
                    return HttpResponse::json(status, &json!({"error": error}));
                }
                crate::worktree_index::ReindexResult::Ok { no_copy: None, .. } => {
                    return HttpResponse::empty(204)
                }
                crate::worktree_index::ReindexResult::Ok {
                    rel_path,
                    no_copy: Some(reason),
                    ..
                } => {
                    return HttpResponse::json(
                        202,
                        &json!({"status": "no_copy", "reason": reason, "path": rel_path}),
                    )
                }
            }
        }
    }

    let Some(runtime) = state.runtime_by_root(project) else {
        // Registered but idle-unloaded → lazy reload + 503 Retry-After (TRA route).
        if let Some(entry_root) = state.registry.root_for(project) {
            if Path::new(&entry_root).exists() {
                state.spawn_bg(move |bg_state| {
                    let _ = bg_state.load_project(&entry_root);
                });
                return retry_response(503, json!({"error": "project not ready: reloading"}), 5);
            }
        }
        return HttpResponse::json(
            404,
            &json!({"error": format!("project not registered: {project}")}),
        );
    };

    let status = runtime.status();
    if status != ProjectStatus::Ready {
        return retry_response(
            503,
            json!({"error": format!("project not ready: {}", status.as_str())}),
            5,
        );
    }

    let root_path = normalize_abs(Path::new(&runtime.root));
    let raw = Path::new(raw_path);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root_path.join(raw)
    };
    let normalized = normalize_abs(&joined);
    let rel = match normalized.strip_prefix(&root_path) {
        Ok(rel_path) => rel_path.to_path_buf(),
        Err(_) => match (fs::canonicalize(&root_path), fs::canonicalize(&normalized)) {
            (Ok(real_root), Ok(real_input)) => match real_input.strip_prefix(&real_root) {
                Ok(rel_path) => rel_path.to_path_buf(),
                Err(_) => {
                    return HttpResponse::json(
                        400,
                        &json!({"error": "path is outside project root"}),
                    )
                }
            },
            _ => return HttpResponse::json(400, &json!({"error": "path is outside project root"})),
        },
    };
    if rel.as_os_str().is_empty() {
        return HttpResponse::json(400, &json!({"error": "path is outside project root"}));
    }
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    let wait_for_result = request
        .query_param("wait")
        .map(|value| value == "1" || value == "true")
        .unwrap_or(false);
    state.poke_activity(Some(&runtime.root));

    if wait_for_result {
        let waiting_since = Instant::now();
        // Own-daemon contention must answer 503 immediately, not block behind
        // the in-flight reindex and then run a redundant second index.
        let _gate = match runtime.reindex_gate.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poison)) => poison.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                return retry_response(
                    503,
                    json!({
                        "error": "reindex_in_progress: another reindex is already running for this project"
                    }),
                    5,
                );
            }
        };
        let lock_dir = state.config.data_dir.join("locks");
        let lock_name = format!("{}-reindex", project_hash(&runtime.root));
        let _lock = match acquire_lock(&lock_dir, &lock_name, "reindex-file-http") {
            Ok(lock) => lock,
            Err(err) => {
                return retry_response(
                    503,
                    json!({"error": format!("reindex_in_progress: {}", err.message)}),
                    5,
                )
            }
        };
        let (mut options, _limits) =
            state.index_options_for(&runtime.root, &runtime.db_path, false);
        options.cancel = Some(runtime.cancel.clone());
        let started = Instant::now();
        match index_paths(&options, &[rel_str.as_str()]) {
            Ok(report) => {
                crate::api_core::record_reindex(
                    state,
                    "http",
                    report.files_indexed as i64,
                    started.elapsed().as_secs_f64() * 1000.0,
                    Some(
                        (waiting_since.elapsed().as_secs_f64() * 1000.0
                            - started.elapsed().as_secs_f64() * 1000.0)
                            .max(0.0),
                    ),
                    false,
                );
                state
                    .registry
                    .update_last_indexed(&runtime.root, &iso8601_now());
                HttpResponse::empty(204)
            }
            Err(err) => {
                crate::api_core::record_reindex(
                    state,
                    "http",
                    0,
                    started.elapsed().as_secs_f64() * 1000.0,
                    None,
                    true,
                );
                HttpResponse::json(500, &json!({"error": err.to_string()}))
            }
        }
    } else {
        // Queue the path per project (deduped, insertion-ordered) and spawn
        // one drain worker; it batches up to QUEUED_REINDEX_MAX_BATCH paths
        // and waits out a busy reindex lock with 250→2000 ms backoff.
        let root = runtime.root.clone();
        if state.enqueue_reindex_file(&root, rel_str.clone()) {
            state.spawn_bg(move |bg_state| drain_reindex_file_queue(bg_state, root));
        }
        HttpResponse::json(202, &json!({"status": "queued", "path": rel_str}))
    }
}

fn drain_reindex_file_queue(state: Arc<State>, root: String) {
    state.drain_reindex_queue(root);
    state.poke_activity(None);
}

// ── clients ──────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct ClientsPayload<'a> {
    clients: &'a [ClientEntry],
}

fn handle_list_clients(state: &Arc<State>) -> HttpResponse {
    let guard = state.clients.lock().unwrap_or_else(|e| e.into_inner());
    HttpResponse::json_serialize(200, &ClientsPayload { clients: &guard })
}

fn handle_register_client(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(err) => {
            return HttpResponse::json(400, &json!({"error": format!("invalid JSON body: {err}")}))
        }
    };
    let id = body
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(id) = id else {
        return HttpResponse::json(400, &json!({"error": "id is required"}));
    };
    let project = body
        .get("project")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(project) = project else {
        return HttpResponse::json(400, &json!({"error": "project is required"}));
    };
    let transport = body
        .get("transport")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("stdio")
        .to_string();
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let now = iso8601_now();
    state.clients_put(ClientEntry {
        id: id.to_string(),
        name: name.clone(),
        project: project.to_string(),
        transport: transport.clone(),
        connected_at: now.clone(),
        last_seen: now,
        pid: crate::daemon::visible_pid(body.get("pid").and_then(Value::as_i64)),
    });
    let mut event = json!({
        "type": "client_connect",
        "clientId": id,
        "transport": transport,
        "project": project,
    });
    if let Some(name) = name {
        event["name"] = json!(name);
    }
    state.events.broadcast(&event);
    state.poke_activity(Some(project));
    HttpResponse::json(201, &json!({ "status": "registered" }))
}

fn handle_update_client(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(err) => {
            return HttpResponse::json(400, &json!({"error": format!("invalid JSON body: {err}")}))
        }
    };
    let id = body.get("id").and_then(Value::as_str).unwrap_or("");
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(updated) = state.clients_update(id, name.clone(), true) {
        let mut event = json!({
            "type": "client_update",
            "clientId": id,
            "project": updated.project,
        });
        if let Some(name) = name {
            event["name"] = json!(name);
        }
        state.events.broadcast(&event);
    }
    HttpResponse::json(200, &json!({ "status": "updated" }))
}

fn handle_delete_client(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    if let Some(id) = request.query_param("id") {
        if let Some(removed) = state.clients_remove(id) {
            state.events.broadcast(&json!({
                "type": "client_disconnect",
                "clientId": id,
                "project": removed.project,
            }));
            state.poke_activity(Some(&removed.project));
        }
    }
    HttpResponse::json(200, &json!({ "status": "removed" }))
}

// ── /api/events (SSE) ────────────────────────────────────────────────────

fn handle_events(state: &Arc<State>, writer: &mut TcpStream) {
    let (subscription_id, receiver) = state.events.subscribe();
    // Initial snapshot of resident project statuses (with a progress object).
    let snapshot: Vec<Value> = state
        .runtime_snapshot()
        .into_iter()
        .map(|runtime| {
            let status = runtime.status();
            let progress = json!({
                "phase": status.as_str(),
                "processed": 0,
                "total": 0,
            });
            project_status_event(
                &runtime.root,
                status.as_str(),
                status.error(),
                Some(progress),
            )
        })
        .collect();
    let stream = match writer.try_clone() {
        Ok(stream) => stream,
        Err(_) => {
            state.events.unsubscribe(subscription_id);
            return;
        }
    };
    let mut sse = match SseStream::start(stream, &[]) {
        Ok(sse) => sse,
        Err(_) => {
            state.events.unsubscribe(subscription_id);
            return;
        }
    };
    for event in &snapshot {
        if sse.send_event(event).is_err() {
            state.events.unsubscribe(subscription_id);
            return;
        }
    }
    let ping_interval = state.config.sse_ping_interval;
    let mut next_ping = Instant::now() + ping_interval;
    loop {
        if state.shutting_down() {
            break;
        }
        if Instant::now() >= next_ping {
            if sse.send_comment("ping").is_err() {
                break;
            }
            next_ping = Instant::now() + ping_interval;
        }
        let wait = next_ping
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(1));
        match receiver.recv_timeout(wait) {
            Ok(event) => {
                if sse.send_event(&event).is_err() {
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if sse.peer_closed() {
            break;
        }
    }
    state.events.unsubscribe(subscription_id);
    sse.finish();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_name_hash_parses_standard_and_falls_back() {
        let (name, hash) = db_name_hash(
            Path::new("/data/index/my-app-0123456789ab.db"),
            "/work/my-app",
        );
        assert_eq!(name, "my-app");
        assert_eq!(hash, "0123456789ab");
        let (name, hash) = db_name_hash(Path::new("/tmp/other.db"), "/work/ünicode");
        assert_eq!(name, project_name("/work/ünicode"));
        assert_eq!(hash, project_hash("/work/ünicode"));
    }

    #[test]
    fn sidecar_stripping_covers_sqlite_suffixes() {
        assert_eq!(strip_db_sidecar("app.db-wal"), "app.db");
        assert_eq!(strip_db_sidecar("app.db-shm"), "app.db");
        assert_eq!(strip_db_sidecar("app.db-journal"), "app.db");
        assert_eq!(strip_db_sidecar("app.db"), "app.db");
    }
}
