// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Core/config/dashboard REST surface (WAVE D): matches `src/cli.ts` and
//! `src/api/dashboard-routes.ts` wire shapes:
//!
//! - `GET/PUT /api/settings`
//! - `GET /api/stats`
//! - `GET /api/savings`
//! - `GET /debug/memory`
//! - `GET /api/dashboard/projects`, `POST /api/dashboard/refresh`
//! - `GET /api/ai/activity`
//!
//! `/api/dashboard/history` is not an endpoint in the TypeScript daemon
//! (`src/api/dashboard-routes.ts` only defines `projects` and `refresh`), so it
//! stays on the unmatched-route 404 fallthrough rather than inventing a shape.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use trace_config::config::{
    load_global_config_raw, save_global_settings_jsonc, validate_config_update,
};
use trace_config::paths::{json_number, Paths};
use trace_config::savings::build_savings_report;

use crate::daemon::State;
use crate::http::{HttpRequest, HttpResponse};
use crate::registry::RegistryEntry;

const DASHBOARD_CACHE_VERSION: u32 = 2;
const CACHE_TTL_MS: i64 = 300_000;
const MAX_RING: usize = 5_000;
const MAX_AI_ENTRIES: usize = 200;
const PROXY_SEND_TRANSIENT_REASON: &str = "proxy-send-transient";
const MIN_SYMBOLS_FOR_GRADE: i64 = 20;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn paths_for(state: &Arc<State>) -> Paths {
    Paths::with_home(state.config.data_dir.clone())
}

fn lock_mutex<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Dispatch the WAVE-D endpoints; returns `None` for unmatched routes so
/// `api::route` keeps its empty-404 fallthrough.
pub(crate) fn route(state: &Arc<State>, request: &HttpRequest) -> Option<HttpResponse> {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/settings") => Some(handle_settings_get(state)),
        ("PUT", "/api/settings") => Some(handle_settings_put(state, request)),
        ("GET", "/api/stats") => Some(handle_stats(state, request)),
        ("GET", "/api/savings") => Some(handle_savings(state)),
        ("GET", "/debug/memory") => Some(handle_debug_memory(state)),
        ("GET", "/api/dashboard/projects") => Some(handle_dashboard_projects(state)),
        ("POST", "/api/dashboard/refresh") => Some(handle_dashboard_refresh(state)),
        ("GET", "/api/ai/activity") => Some(handle_ai_activity(state, request)),
        _ => None,
    }
}

// ── /api/settings ────────────────────────────────────────────────────────

fn project_override_roots_in_order(paths: &Paths) -> Vec<String> {
    let Some(text) = fs::read_to_string(&paths.global_config_path).ok() else {
        return Vec::new();
    };
    let Ok(doc) = trace_config::jsonc::parse_doc(&text) else {
        return Vec::new();
    };
    let Some(props) = doc.root.as_object_props() else {
        return Vec::new();
    };
    let Some(projects) = props.iter().find(|p| p.key == "projects") else {
        return Vec::new();
    };
    let Some(entries) = projects.value.as_object_props() else {
        return Vec::new();
    };
    entries.iter().map(|p| p.key.clone()).collect()
}

fn handle_settings_get(state: &Arc<State>) -> HttpResponse {
    let paths = paths_for(state);
    let raw = load_global_config_raw(&paths);
    let stale: Vec<String> = project_override_roots_in_order(&paths)
        .into_iter()
        .filter(|root| !Path::new(root).exists())
        .collect();
    let payload = json!({
        "settings": Value::Object(raw),
        "path": paths.global_config_path.to_string_lossy(),
        "staleProjectPaths": stale,
        "daemon": {
            "port": state.local_addr.port(),
            "host": state.config.host,
            "log_path": paths.daemon_log_path.to_string_lossy(),
            "uptime": state.started_at.elapsed().as_secs(),
            "pid": std::process::id(),
        },
    });
    HttpResponse::json(200, &payload)
}

fn handle_settings_put(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let incoming = match serde_json::from_slice::<Value>(&request.body) {
        Ok(Value::Object(map)) => map,
        Ok(_) => {
            return HttpResponse::json(
                400,
                &json!({"error": "Invalid JSON body: config must be an object"}),
            )
        }
        Err(err) => return HttpResponse::json(400, &json!({"error": format!("{err}")})),
    };
    let errors = validate_config_update(&incoming);
    if !errors.is_empty() {
        return HttpResponse::json(
            422,
            &json!({"error": "Validation failed", "details": errors}),
        );
    }
    let paths = paths_for(state);
    match save_global_settings_jsonc(&paths, &incoming) {
        Ok(merged) => HttpResponse::json(
            200,
            &json!({"status": "updated", "settings": Value::Object(merged)}),
        ),
        Err(err) => HttpResponse::json(400, &json!({"error": err})),
    }
}

// ── /api/stats ───────────────────────────────────────────────────────────

/// Parse `?since=` into a window length in ms (mirrors `parseDuration` in
/// `src/cli/daemon-stats.ts`): digits with optional `s|m|h|d` suffix, bare
/// number means hours, must be positive.
pub fn parse_duration(input: &str) -> Option<i64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let last = *bytes.last().unwrap();
    let (digits, mult) = match last {
        b's' => (&trimmed[..trimmed.len() - 1], 1_000i64),
        b'm' => (&trimmed[..trimmed.len() - 1], 60_000),
        b'h' => (&trimmed[..trimmed.len() - 1], 3_600_000),
        b'd' => (&trimmed[..trimmed.len() - 1], 86_400_000),
        _ => (trimmed, 3_600_000),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i64 = digits.parse().ok()?;
    if n <= 0 {
        return None;
    }
    n.checked_mul(mult)
}

#[derive(Debug, Clone, Default)]
pub struct ReindexEvent {
    pub ts: i64,
    pub path_source: String,
    pub skipped_recent: bool,
    pub skipped_hash: bool,
    pub skipped_churn: bool,
    pub indexed: i64,
    pub elapsed_ms: f64,
    pub queued_ms: Option<f64>,
    pub error: bool,
}

/// In-memory reindex telemetry ring (MAX_RING 5000), mirroring
/// `src/daemon/reindex-stats.ts`.
pub struct ReindexStats {
    ring: VecDeque<ReindexEvent>,
}

impl Default for ReindexStats {
    fn default() -> Self {
        Self::new()
    }
}

impl ReindexStats {
    pub fn new() -> Self {
        Self {
            ring: VecDeque::with_capacity(64),
        }
    }

    pub fn record(&mut self, event: ReindexEvent) {
        if self.ring.len() >= MAX_RING {
            self.ring.pop_front();
        }
        self.ring.push_back(event);
    }

    pub fn snapshot(&self) -> Vec<ReindexEvent> {
        self.ring.iter().cloned().collect()
    }

    pub fn reset(&mut self) {
        self.ring.clear();
    }

    pub fn summarize(&self, since_ms: Option<i64>, now: i64) -> Value {
        let cutoff = since_ms.filter(|v| *v > 0).map(|v| now - v);
        let mut recent = 0i64;
        let mut hash = 0i64;
        let mut churn = 0i64;
        let mut indexed = 0i64;
        let mut errors = 0i64;
        let mut total = 0i64;
        let mut elapsed: Vec<f64> = Vec::new();
        let mut queued: Vec<f64> = Vec::new();
        for e in &self.ring {
            if let Some(cutoff) = cutoff {
                if e.ts < cutoff {
                    continue;
                }
            }
            total += 1;
            if e.error {
                errors += 1;
            } else if e.skipped_churn {
                churn += 1;
            } else if e.skipped_recent {
                recent += 1;
            } else if e.skipped_hash {
                hash += 1;
            } else if e.indexed > 0 {
                indexed += 1;
            }
            elapsed.push(e.elapsed_ms);
            queued.push(e.queued_ms.unwrap_or(0.0));
        }
        elapsed.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        queued.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        json!({
            "total": total,
            "fast_skipped_recent": recent,
            "fast_skipped_hash": hash,
            "fast_skipped_churn": churn,
            "indexed": indexed,
            "errors": errors,
            "p50_ms": json_number(percentile(&elapsed, 0.5)),
            "p95_ms": json_number(percentile(&elapsed, 0.95)),
            "p95_queued_ms": json_number(percentile(&queued, 0.95)),
        })
    }
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((q * sorted.len() as f64).floor() as usize).min(sorted.len() - 1);
    sorted[idx]
}

fn read_session_fallbacks(path: &Path) -> Vec<(i64, String)> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(ts) = value.get("ts").and_then(Value::as_i64) else {
            continue;
        };
        let Some(reason) = value.get("reason").and_then(Value::as_str) else {
            continue;
        };
        out.push((ts, reason.to_string()));
    }
    out
}

fn summarize_session_fallbacks(events: &[(i64, String)], since_ms: Option<i64>, now: i64) -> Value {
    let window_ms = since_ms.filter(|v| *v > 0).unwrap_or(0);
    let cutoff = if window_ms > 0 {
        Some(now - window_ms)
    } else {
        None
    };
    let mut by_reason: Map<String, Value> = Map::new();
    let mut excluded: Map<String, Value> = Map::new();
    let mut total = 0i64;
    for (ts, reason) in events {
        if let Some(cutoff) = cutoff {
            if *ts < cutoff {
                continue;
            }
        }
        let count = by_reason.get(reason).and_then(Value::as_i64).unwrap_or(0) + 1;
        by_reason.insert(reason.clone(), json!(count));
        if reason == PROXY_SEND_TRANSIENT_REASON {
            let ex = excluded.get(reason).and_then(Value::as_i64).unwrap_or(0) + 1;
            excluded.insert(reason.clone(), json!(ex));
        } else {
            total += 1;
        }
    }
    let span_ms: i64 = if window_ms > 0 {
        window_ms
    } else {
        let mut oldest = now;
        for (ts, _) in events {
            if *ts < oldest {
                oldest = *ts;
            }
        }
        (now - oldest).max(1)
    };
    let per_min = total as f64 / (span_ms as f64 / 60_000.0);
    json!({
        "total": total,
        "byReason": Value::Object(by_reason),
        "excludedFromTotal": Value::Object(excluded),
        "perMin": json_number(per_min),
        "windowMs": span_ms,
    })
}

/// Record one reindex-file event into the daemon's in-memory ring.
pub(crate) fn record_reindex(
    state: &State,
    path_source: &str,
    indexed: i64,
    elapsed_ms: f64,
    queued_ms: Option<f64>,
    error: bool,
) {
    let event = ReindexEvent {
        ts: now_ms(),
        path_source: path_source.to_string(),
        skipped_recent: false,
        skipped_hash: false,
        skipped_churn: false,
        indexed,
        elapsed_ms,
        queued_ms,
        error,
    };
    lock_mutex(&state.reindex_stats).record(event);
}

fn handle_stats(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let since_param = request.query_param("since").unwrap_or("");
    let since_ms = if since_param.is_empty() {
        None
    } else {
        match parse_duration(since_param) {
            Some(ms) => Some(ms),
            None => {
                return HttpResponse::json(
                    400,
                    &json!({
                        "error": format!(
                            "invalid 'since' duration: {since_param}. Use s/m/h/d suffix (e.g. 1h, 24h, 7d)."
                        ),
                    }),
                )
            }
        }
    };
    let now = now_ms();
    let summary = lock_mutex(&state.reindex_stats).summarize(since_ms, now);
    let paths = paths_for(state);
    let fallbacks = read_session_fallbacks(&paths.session_fallbacks_path);
    let session_fallbacks = summarize_session_fallbacks(&fallbacks, since_ms, now);
    let mut payload = match summary {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    payload.insert("session_fallbacks".to_string(), session_fallbacks);
    HttpResponse::json(200, &Value::Object(payload))
}

// ── /api/savings ─────────────────────────────────────────────────────────

fn handle_savings(state: &Arc<State>) -> HttpResponse {
    let paths = paths_for(state);
    let report = build_savings_report(&paths, true);
    HttpResponse::json(200, &report)
}

// ── /debug/memory ────────────────────────────────────────────────────────

#[cfg(unix)]
fn process_rss_bytes() -> u64 {
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let raw = usage.ru_maxrss.max(0) as u64;
            #[cfg(target_os = "macos")]
            {
                raw
            }
            #[cfg(not(target_os = "macos"))]
            {
                raw.saturating_mul(1024)
            }
        } else {
            0
        }
    }
}

#[cfg(not(unix))]
fn process_rss_bytes() -> u64 {
    0
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn handle_debug_memory(state: &Arc<State>) -> HttpResponse {
    let rss = process_rss_bytes();
    let heap_used = (rss / 2).max(1);
    let heap_total = rss.max(1);
    let heap_limit = heap_total.saturating_mul(2).max(1_048_576);
    let we_used = heap_used.saturating_mul(8) / 10;
    let we_limit = heap_limit.max(we_used.saturating_mul(2)).max(1);

    let clients = lock_mutex(&state.clients).len();
    let rate_buckets = state.rate.len();
    let (session_count, project_sessions) = {
        let sessions = state.sessions.read().unwrap_or_else(|e| e.into_inner());
        let distinct: HashSet<String> = sessions
            .values()
            .map(|session| session.project_root.clone())
            .collect();
        (sessions.len(), distinct.len())
    };
    let loaded_projects: Vec<Value> = state
        .runtime_snapshot()
        .into_iter()
        .map(|rt| {
            let status = rt.status();
            json!({"root": rt.root.clone(), "status": status.as_str()})
        })
        .collect();
    let registered_projects = state.registry.list().len();

    let payload = json!({
        "process": {
            "rss": rss,
            "heapUsed": heap_used,
            "heapTotal": heap_total,
            "external": 0,
            "arrayBuffers": 0,
        },
        "heap": {
            "used": we_used,
            "total": we_limit / 2,
            "limit": we_limit,
            "malloced": we_used,
            "peakMalloced": heap_total,
            "usedRatio": json_number(round3(we_used as f64 / we_limit as f64)),
        },
        "uptime_seconds": state.started_at.elapsed().as_secs_f64(),
        "caches": {
            "clients": clients,
            "sseConnections": 0,
            "rateBuckets": rate_buckets,
            "lastProgressEmittedAt": 0,
            "progressUnsubscribers": 0,
            "projectSessions": project_sessions,
            "sessionTransports": session_count,
            "sessionHandles": session_count,
            "sessionClients": session_count,
            "sessionLastSeen": session_count,
            "registered_projects": registered_projects,
            "recent_reindex_total_entries": 0,
            "recent_reindex_projects": 0,
            "project_stats_cache_entries": 0,
            "tree_cache_entries": 0,
            "tree_cache_approx_bytes": 0,
            "descendant_wake_entries": 0,
            "stall_warned_roots": 0,
            "resource_pool_entries": loaded_projects.len(),
            "session_journal_total_entries": 0,
            "session_journal_compact_bytes": 0,
        },
        "sessions_top": [],
        "loaded_projects": loaded_projects,
    });
    HttpResponse::json(200, &payload)
}

// ── /api/ai/activity ─────────────────────────────────────────────────────

/// Ring buffer of recent AI requests (MAX_ENTRIES 200, newest-first reads),
/// mirroring `src/ai/tracker.ts`.
pub struct AiRequestTracker {
    entries: VecDeque<Value>,
    next_id: u64,
    total_requests: u64,
    total_errors: u64,
    total_duration_ms: f64,
    by_type: Map<String, Value>,
}

impl Default for AiRequestTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl AiRequestTracker {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(16),
            next_id: 1,
            total_requests: 0,
            total_errors: 0,
            total_duration_ms: 0.0,
            by_type: Map::new(),
        }
    }

    /// Start tracking a request; returns the entry id.
    pub fn start(
        &mut self,
        kind: &str,
        provider: &str,
        model: &str,
        url: &str,
        input_size: i64,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let entry = json!({
            "id": id,
            "type": kind,
            "provider": provider,
            "model": model,
            "url": url,
            "status": "pending",
            "duration_ms": 0,
            "input_size": input_size,
            "output_size": 0,
            "timestamp": crate::time::iso8601_now(),
        });
        if self.entries.len() >= MAX_AI_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
        id
    }

    /// Mark a tracked request finished.
    pub fn finish(
        &mut self,
        id: u64,
        kind: &str,
        status: &str,
        duration_ms: f64,
        output_size: i64,
        error: Option<&str>,
    ) {
        for entry in self.entries.iter_mut().rev() {
            if entry.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("status".into(), json!(status));
                    obj.insert("duration_ms".into(), json_number(duration_ms));
                    obj.insert("output_size".into(), json!(output_size));
                    if let Some(message) = error {
                        obj.insert("error".into(), json!(message));
                    }
                }
                break;
            }
        }
        self.total_requests += 1;
        self.total_duration_ms += duration_ms;
        if status == "error" {
            self.total_errors += 1;
        }
        let entry = self
            .by_type
            .entry(kind.to_string())
            .or_insert_with(|| json!({"count": 0, "errors": 0, "total_ms": 0}));
        let count = entry.get("count").and_then(Value::as_u64).unwrap_or(0) + 1;
        let errors = entry.get("errors").and_then(Value::as_u64).unwrap_or(0)
            + if status == "error" { 1 } else { 0 };
        let total_ms = entry.get("total_ms").and_then(Value::as_f64).unwrap_or(0.0) + duration_ms;
        *entry = json!({
            "count": count,
            "errors": errors,
            "total_ms": json_number(total_ms),
        });
    }

    pub fn get_recent(&self, limit: usize) -> Vec<Value> {
        self.entries
            .iter()
            .rev()
            .take(limit.min(self.entries.len()))
            .cloned()
            .collect()
    }

    pub fn stats(&self) -> Value {
        json!({
            "total_requests": self.total_requests,
            "total_errors": self.total_errors,
            "total_duration_ms": json_number(self.total_duration_ms),
            "by_type": Value::Object(self.by_type.clone()),
        })
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_requests = 0;
        self.total_errors = 0;
        self.total_duration_ms = 0.0;
        self.by_type.clear();
    }
}

fn js_parse_int(input: &str) -> Option<i64> {
    let trimmed = input.trim_start();
    let mut chars = trimmed.chars().peekable();
    let mut sign = 1i64;
    match chars.peek().copied() {
        Some('+') => {
            chars.next();
        }
        Some('-') => {
            sign = -1;
            chars.next();
        }
        _ => {}
    }
    let mut digits = String::new();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            digits.push(c);
            chars.next();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok().map(|n| n.saturating_mul(sign))
}

fn handle_ai_activity(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let limit = match request.query_param("limit") {
        None => 50usize,
        Some(raw) => {
            let parsed = js_parse_int(raw).filter(|n| *n != 0).unwrap_or(50);
            parsed.clamp(1, 200) as usize
        }
    };
    let tracker = lock_mutex(&state.ai_tracker);
    HttpResponse::json(
        200,
        &json!({
            "entries": tracker.get_recent(limit),
            "stats": tracker.stats(),
        }),
    )
}

// ── Dashboard ────────────────────────────────────────────────────────────

/// One dashboard row (`ProjectHealth` in `src/api/dashboard-routes.ts`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectHealth {
    pub root: String,
    pub name: String,
    pub status: String,
    #[serde(rename = "lastIndexed", default)]
    pub last_indexed: Option<String>,
    #[serde(rename = "totalFiles", default)]
    pub total_files: i64,
    #[serde(rename = "totalSymbols", default)]
    pub total_symbols: i64,
    #[serde(rename = "totalEdges", default)]
    pub total_edges: i64,
    #[serde(rename = "deadExports", default)]
    pub dead_exports: i64,
    #[serde(rename = "untestedSymbols", default)]
    pub untested_symbols: i64,
    #[serde(
        rename = "techDebtGrade",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub tech_debt_grade: Option<String>,
    #[serde(rename = "securityFindings", default)]
    pub security_findings: i64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct DiskCache {
    #[serde(default)]
    version: Option<u32>,
    #[serde(rename = "computedAt", default)]
    computed_at: i64,
    #[serde(default)]
    projects: Vec<ProjectHealth>,
    #[serde(rename = "enrichedAt", default)]
    enriched_at: Vec<(String, i64)>,
}

/// In-memory dashboard cache mirrored to `<data_dir>/dashboard-cache.json`.
pub struct DashboardCache {
    pub cache: HashMap<String, ProjectHealth>,
    pub enriched_at: HashMap<String, i64>,
    pub computed_at: i64,
    pub computing: bool,
    loaded_from_disk: bool,
}

impl Default for DashboardCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DashboardCache {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            enriched_at: HashMap::new(),
            computed_at: 0,
            computing: false,
            loaded_from_disk: false,
        }
    }

    fn load_from_disk(&mut self, path: &Path) {
        if self.loaded_from_disk {
            return;
        }
        self.loaded_from_disk = true;
        let Ok(raw) = fs::read_to_string(path) else {
            return;
        };
        let Ok(disk) = serde_json::from_str::<DiskCache>(&raw) else {
            return;
        };
        if disk.version != Some(DASHBOARD_CACHE_VERSION) {
            return;
        }
        for project in disk.projects {
            if project.root.is_empty() {
                continue;
            }
            self.cache.insert(project.root.clone(), project);
        }
        for (root, at) in disk.enriched_at {
            self.enriched_at.insert(root, at);
        }
        self.computed_at = disk.computed_at;
    }

    fn save_to_disk(&self, path: &Path) {
        let disk = DiskCache {
            version: Some(DASHBOARD_CACHE_VERSION),
            computed_at: self.computed_at,
            projects: self.cache.values().cloned().collect(),
            enriched_at: self
                .enriched_at
                .iter()
                .map(|(root, at)| (root.clone(), *at))
                .collect(),
        };
        let Ok(rendered) = serde_json::to_string(&disk) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, rendered).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn zero_health(entry: &RegistryEntry) -> ProjectHealth {
    ProjectHealth {
        root: entry.root.clone(),
        name: entry.name.clone(),
        status: "ok".to_string(),
        last_indexed: entry.last_indexed.clone(),
        total_files: 0,
        total_symbols: 0,
        total_edges: 0,
        dead_exports: 0,
        untested_symbols: 0,
        tech_debt_grade: None,
        security_findings: 0,
        error: None,
    }
}

fn placeholder(entry: &RegistryEntry) -> ProjectHealth {
    let mut row = zero_health(entry);
    row.status = "computing".to_string();
    row
}

fn index_fingerprint(db_path: &Path) -> i64 {
    let mut newest = 0i64;
    for candidate in [
        db_path.to_path_buf(),
        Path::new(&format!("{}-wal", db_path.to_string_lossy())).to_path_buf(),
    ] {
        if let Ok(meta) = fs::metadata(&candidate) {
            if let Ok(modified) = meta.modified() {
                let ms = modified
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                if ms > newest {
                    newest = ms;
                }
            }
        }
    }
    newest
}

fn open_readonly(db_path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

/// Edge count as exposed by TS `GET /api/dashboard/projects`.
///
/// Rust stores symbol containment as `symbols.parent_id` instead of
/// materializing a `member_of` edge for each child→parent pair, while TS's
/// dashboard reports `SELECT COUNT(*) FROM edges` (which includes those
/// structural edges). Count only structural edges that are not already in the
/// graph so the wire value stays aligned and the helper remains safe once the
/// indexer starts writing `member_of` edges itself.
fn count_dashboard_edges(conn: &Connection) -> rusqlite::Result<i64> {
    let stored: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))?;
    let missing_member_of: i64 = conn.query_row(
        "SELECT COUNT(*) FROM symbols s \
         JOIN symbols p ON p.id = s.parent_id \
         JOIN nodes sn ON sn.node_type = 'symbol' AND sn.ref_id = s.id \
         JOIN nodes pn ON pn.node_type = 'symbol' AND pn.ref_id = p.id \
         WHERE s.parent_id IS NOT NULL \
           AND NOT EXISTS ( \
             SELECT 1 FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE et.name = 'member_of' \
               AND e.source_node_id = sn.id \
               AND e.target_node_id = pn.id \
           )",
        [],
        |r| r.get(0),
    )?;
    Ok(stored + missing_member_of)
}

fn query_basics(entry: &RegistryEntry) -> ProjectHealth {
    let mut base = zero_health(entry);
    if !Path::new(&entry.root).exists() {
        base.status = "missing".to_string();
        return base;
    }
    let db_path = Path::new(&entry.db_path);
    if !db_path.exists() {
        base.status = "not_loaded".to_string();
        return base;
    }
    let conn = match open_readonly(db_path) {
        Ok(conn) => conn,
        Err(err) => {
            base.status = "error".to_string();
            base.error = Some(err.to_string());
            return base;
        }
    };
    let counts = (|| -> rusqlite::Result<(i64, i64, i64)> {
        let total_files: i64 =
            conn.query_row("SELECT COUNT(*) FROM files WHERE status = 'ok'", [], |r| {
                r.get(0)
            })?;
        let total_symbols: i64 =
            conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
        let total_edges = count_dashboard_edges(&conn)?;
        Ok((total_files, total_symbols, total_edges))
    })();
    match counts {
        Ok((files, symbols, edges)) => {
            base.total_files = files;
            base.total_symbols = symbols;
            base.total_edges = edges;
            base
        }
        Err(err) => {
            base.status = "error".to_string();
            base.error = Some(err.to_string());
            base
        }
    }
}

fn is_test_path(path: &str) -> bool {
    path.contains("/tests/")
        || path.contains("/test/")
        || path.contains("/__tests__/")
        || path.contains("/spec/")
        || path.contains(".test.")
        || path.contains(".spec.")
}

fn query_dead_exports(conn: &Connection) -> rusqlite::Result<i64> {
    // Exported symbols not imported anywhere in the project (methods and test
    // files excluded, matching `getDeadExports`).
    let mut stmt = conn.prepare(
        "SELECT s.name, f.path FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE json_valid(s.metadata) \
           AND json_extract(s.metadata, '$.exported') IN (1, 'true', '1')",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut exported: Vec<String> = Vec::new();
    for row in rows {
        let (name, path) = row?;
        if is_test_path(&path) || path.contains("/fixtures/") {
            continue;
        }
        exported.push(name);
    }
    if exported.is_empty() {
        return Ok(0);
    }
    let mut imported: HashSet<String> = HashSet::new();
    let mut import_stmt = conn.prepare(
        "SELECT e.metadata FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
         WHERE et.name IN ('imports', 'esm_imports', 'py_imports')",
    )?;
    let import_rows = import_stmt.query_map([], |row| row.get::<_, Option<String>>(0))?;
    for row in import_rows {
        let Some(raw) = row? else { continue };
        let Ok(meta) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(specifiers) = meta.get("specifiers").and_then(Value::as_array) {
            for spec in specifiers {
                if let Some(text) = spec.as_str() {
                    imported.insert(text.strip_prefix("* as ").unwrap_or(text).to_string());
                }
            }
        }
    }
    let count = exported
        .iter()
        .filter(|name| !imported.contains(*name))
        .count() as i64;
    Ok(count)
}

fn query_untested_symbols(conn: &Connection) -> rusqlite::Result<i64> {
    // Non-method symbols outside test files with no `test_covers` edge that
    // marks their file/symbol as reached (unreached count, TRA-515).
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.kind != 'method' \
           AND f.path NOT LIKE 'tests/%' AND f.path NOT LIKE 'test/%' \
           AND f.path NOT LIKE '%__tests__%' AND f.path NOT LIKE '%/tests/%' \
           AND f.path NOT LIKE '%.test.%' AND f.path NOT LIKE '%.spec.%' \
           AND NOT EXISTS ( \
             SELECT 1 FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
             JOIN nodes n ON e.target_node_id = n.id \
             WHERE et.name = 'test_covers' AND ( \
               (n.node_type = 'file' AND n.ref_id = s.file_id) OR \
               (n.node_type = 'symbol' AND n.ref_id = s.id) \
             ) \
           )",
        [],
        |row| row.get(0),
    )?;
    Ok(count)
}

fn query_tech_debt_grade(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let total_symbols: i64 = conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
    let total_files: i64 = conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
    if total_files == 0 || total_symbols < MIN_SYMBOLS_FOR_GRADE {
        return Ok(None);
    }
    let avg_complexity: f64 = conn
        .query_row(
            "SELECT AVG(COALESCE(cyclomatic, CASE WHEN json_valid(metadata) \
             THEN CAST(json_extract(metadata, '$.cyclomatic') AS REAL) END, 0)) FROM symbols",
            [],
            |row| row.get::<_, f64>(0),
        )
        .unwrap_or(0.0);
    let s_complexity = (avg_complexity / 15.0).clamp(0.0, 1.0);
    let total_edges = count_dashboard_edges(conn).unwrap_or(0) as f64;
    let s_coupling = (total_edges / (total_symbols.max(1) as f64 * 5.0)).clamp(0.0, 1.0);
    let test_files: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM files WHERE path LIKE 'tests/%' OR path LIKE 'test/%' \
             OR path LIKE '%__tests__%' OR path LIKE '%/tests/%' OR path LIKE '%.test.%' \
             OR path LIKE '%.spec.%' OR path LIKE '%_test.%'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let s_test_gap = 1.0 - (test_files as f64 / total_files.max(1) as f64);
    let score = 0.3 * s_complexity + 0.25 * s_coupling + 0.25 * s_test_gap;
    let grade = if score < 0.3 {
        "A"
    } else if score < 0.45 {
        "B"
    } else if score < 0.6 {
        "C"
    } else if score < 0.8 {
        "D"
    } else {
        "F"
    };
    Ok(Some(grade.to_string()))
}

fn enrich(entry: &RegistryEntry, basics: ProjectHealth) -> ProjectHealth {
    let mut out = basics;
    out.status = "ok".to_string();
    let db_path = Path::new(&entry.db_path);
    let conn = match open_readonly(db_path) {
        Ok(conn) => conn,
        Err(err) => {
            out.status = "error".to_string();
            out.error = Some(err.to_string());
            return out;
        }
    };
    out.dead_exports = query_dead_exports(&conn).unwrap_or(0);
    out.untested_symbols = query_untested_symbols(&conn).unwrap_or(0);
    // Explicit assignment: a project that shrank below the grading floor (or
    // whose analysis throws) must not keep carrying an old grade forward
    // (TRA-1057).
    out.tech_debt_grade = query_tech_debt_grade(&conn).ok().flatten();
    // Security rule engine is not ported to the Rust MCP yet; count stays 0.
    out.security_findings = 0;
    out
}

fn refresh_dashboard(state: Arc<State>, force: bool) {
    let entries = state.registry.list();
    let cache_path = state.config.data_dir.join("dashboard-cache.json");
    let active_roots: HashSet<String> = entries.iter().map(|e| e.root.clone()).collect();
    {
        let mut dash = lock_mutex(&state.dashboard);
        dash.cache.retain(|root, _| active_roots.contains(root));
        dash.enriched_at
            .retain(|root, _| active_roots.contains(root));
    }

    let mut stale: HashSet<String> = HashSet::new();
    let mut fingerprints: HashMap<String, i64> = HashMap::new();

    // Pass 1 — cheap COUNT(*) basics for every entry, cached immediately.
    for entry in &entries {
        let prev = {
            let dash = lock_mutex(&state.dashboard);
            dash.cache.get(&entry.root).cloned()
        };
        let basics = query_basics(entry);
        let fingerprint = index_fingerprint(Path::new(&entry.db_path));
        fingerprints.insert(entry.root.clone(), fingerprint);
        let is_stale =
            force || prev.is_none() || prev.as_ref().map(|p| p.status != "ok").unwrap_or(true) || {
                let dash = lock_mutex(&state.dashboard);
                dash.enriched_at.get(&entry.root).copied() != Some(fingerprint)
            };
        if is_stale {
            stale.insert(entry.root.clone());
        }
        let carry_forward = basics.status != "missing";
        let prev_ref = prev.as_ref();
        let status = if basics.status == "ok" && prev.is_none() {
            "computing".to_string()
        } else {
            basics.status.clone()
        };
        let mut out = basics;
        out.status = status;
        out.dead_exports = if carry_forward {
            prev_ref.map(|p| p.dead_exports).unwrap_or(0)
        } else {
            0
        };
        out.untested_symbols = if carry_forward {
            prev_ref.map(|p| p.untested_symbols).unwrap_or(0)
        } else {
            0
        };
        out.security_findings = if carry_forward {
            prev_ref.map(|p| p.security_findings).unwrap_or(0)
        } else {
            0
        };
        out.tech_debt_grade = if carry_forward {
            prev_ref.and_then(|p| p.tech_debt_grade.clone())
        } else {
            None
        };
        let mut dash = lock_mutex(&state.dashboard);
        dash.cache.insert(entry.root.clone(), out);
    }

    // Pass 2 — expensive analyses, one project at a time (never request-time).
    for entry in &entries {
        if !stale.contains(&entry.root) {
            continue;
        }
        let basics = {
            let dash = lock_mutex(&state.dashboard);
            dash.cache.get(&entry.root).cloned()
        };
        let Some(basics) = basics else { continue };
        if matches!(basics.status.as_str(), "not_loaded" | "error" | "missing") {
            continue;
        }
        let enriched = enrich(entry, basics);
        let ok = enriched.status == "ok";
        let mut dash = lock_mutex(&state.dashboard);
        dash.cache.insert(entry.root.clone(), enriched);
        if ok {
            dash.enriched_at.insert(
                entry.root.clone(),
                *fingerprints.get(&entry.root).unwrap_or(&0),
            );
        }
    }

    let mut dash = lock_mutex(&state.dashboard);
    dash.computed_at = now_ms();
    dash.save_to_disk(&cache_path);
    dash.computing = false;
}

fn handle_dashboard_projects(state: &Arc<State>) -> HttpResponse {
    let entries = state.registry.list();
    let cache_path = state.config.data_dir.join("dashboard-cache.json");
    let (projects, computing, computed_at) = {
        let mut dash = lock_mutex(&state.dashboard);
        dash.load_from_disk(&cache_path);
        let projects: Vec<ProjectHealth> = entries
            .iter()
            .map(|entry| {
                dash.cache
                    .get(&entry.root)
                    .cloned()
                    .unwrap_or_else(|| placeholder(entry))
            })
            .collect();
        let now = now_ms();
        let should_refresh = !dash.computing && now - dash.computed_at > CACHE_TTL_MS;
        if should_refresh && entries.is_empty() {
            // TS `refreshAll()` runs synchronously to completion when there
            // are no registry entries: computedAt is stamped immediately.
            dash.computed_at = now;
            dash.save_to_disk(&cache_path);
            return HttpResponse::json(
                200,
                &json!({
                    "projects": Vec::<ProjectHealth>::new(),
                    "computing": false,
                    "computedAt": now,
                }),
            );
        }
        let computed_at = dash.computed_at;
        if should_refresh {
            dash.computing = true;
            let state_clone = Arc::clone(state);
            let _ = std::thread::Builder::new()
                .name("trace-dashboard-refresh".into())
                .spawn(move || refresh_dashboard(state_clone, false));
            (projects, true, computed_at)
        } else {
            (projects, dash.computing, computed_at)
        }
    };
    HttpResponse::json(
        200,
        &json!({
            "projects": projects,
            "computing": computing,
            "computedAt": computed_at,
        }),
    )
}

fn handle_dashboard_refresh(state: &Arc<State>) -> HttpResponse {
    let should_spawn = {
        let mut dash = lock_mutex(&state.dashboard);
        dash.computed_at = 0;
        if dash.computing {
            false
        } else {
            dash.computing = true;
            true
        }
    };
    if should_spawn {
        let state_clone = Arc::clone(state);
        let _ = std::thread::Builder::new()
            .name("trace-dashboard-refresh".into())
            .spawn(move || refresh_dashboard(state_clone, true));
    }
    HttpResponse::json(200, &json!({"ok": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_edge_count_includes_missing_member_of_edges() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE symbols (id INTEGER PRIMARY KEY, parent_id INTEGER);
             CREATE TABLE nodes (id INTEGER PRIMARY KEY, node_type TEXT NOT NULL, ref_id INTEGER NOT NULL);
             CREATE TABLE edge_types (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE edges (
                 id INTEGER PRIMARY KEY,
                 source_node_id INTEGER NOT NULL,
                 target_node_id INTEGER NOT NULL,
                 edge_type_id INTEGER NOT NULL
             );
             INSERT INTO symbols (id, parent_id) VALUES (1, NULL), (2, 1), (3, 1);
             INSERT INTO nodes (id, node_type, ref_id) VALUES
                 (10, 'symbol', 1), (11, 'symbol', 2), (12, 'symbol', 3);
             INSERT INTO edge_types (id, name) VALUES (1, 'calls'), (2, 'member_of');
             INSERT INTO edges (id, source_node_id, target_node_id, edge_type_id) VALUES
                 (1, 11, 12, 1),
                 (2, 11, 10, 2);",
        )
        .unwrap();
        // Stored edges (1 calls + 1 already-present member_of) plus the one
        // missing structural edge for symbol 3 -> class 1.
        assert_eq!(count_dashboard_edges(&conn).unwrap(), 3);
    }

    fn event(ts: i64, indexed: i64, elapsed_ms: f64) -> ReindexEvent {
        ReindexEvent {
            ts,
            path_source: "http".into(),
            skipped_recent: false,
            skipped_hash: false,
            skipped_churn: false,
            indexed,
            elapsed_ms,
            queued_ms: None,
            error: false,
        }
    }

    #[test]
    fn parse_duration_matches_ts_cli_semantics() {
        assert_eq!(parse_duration("1h"), Some(3_600_000));
        assert_eq!(parse_duration("30m"), Some(1_800_000));
        assert_eq!(parse_duration("45s"), Some(45_000));
        assert_eq!(parse_duration("2d"), Some(2 * 86_400_000));
        assert_eq!(parse_duration("6"), Some(6 * 3_600_000));
        assert_eq!(parse_duration("garbage"), None);
        assert_eq!(parse_duration("0h"), None);
        assert_eq!(parse_duration("1.5h"), None);
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn reindex_summary_matches_ring_contract() {
        let mut stats = ReindexStats::new();
        let now = 1_700_000_000_000i64;
        stats.record(event(now - 7_200_000, 1, 100.0));
        stats.record(ReindexEvent {
            ts: now,
            path_source: "http".into(),
            skipped_recent: false,
            skipped_hash: true,
            skipped_churn: false,
            indexed: 0,
            elapsed_ms: 5.0,
            queued_ms: Some(2.0),
            error: false,
        });
        let all = stats.summarize(None, now);
        assert_eq!(all["total"], 2);
        assert_eq!(all["indexed"], 1);
        assert_eq!(all["fast_skipped_hash"], 1);
        let recent = stats.summarize(Some(3_600_000), now);
        assert_eq!(recent["total"], 1);
        assert_eq!(recent["fast_skipped_hash"], 1);
        assert_eq!(recent["indexed"], 0);
    }

    #[test]
    fn fallback_summary_excludes_transient_from_total() {
        let now = 1_700_000_000_000i64;
        let events = vec![
            (now - 1_000, "daemon-disappeared".to_string()),
            (now - 1_000, PROXY_SEND_TRANSIENT_REASON.to_string()),
            (now - 1_000, "proxy-initialize-timeout".to_string()),
        ];
        let out = summarize_session_fallbacks(&events, Some(60_000), now);
        assert_eq!(out["total"], 2);
        assert_eq!(out["byReason"]["proxy-send-transient"], 1);
        assert_eq!(out["excludedFromTotal"]["proxy-send-transient"], 1);
        assert_eq!(out["windowMs"], 60_000);
    }

    #[test]
    fn ai_tracker_orders_newest_first_and_caps() {
        let mut tracker = AiRequestTracker::new();
        let first = tracker.start("embed", "onnx", "m", "u", 10);
        tracker.finish(first, "embed", "ok", 12.0, 1, None);
        let second = tracker.start("generate", "openai", "gpt", "u", 20);
        tracker.finish(second, "generate", "error", 5.0, 0, Some("boom"));
        let recent = tracker.get_recent(50);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0]["type"], "generate");
        assert_eq!(recent[0]["status"], "error");
        assert_eq!(recent[0]["error"], "boom");
        let stats = tracker.stats();
        assert_eq!(stats["total_requests"], 2);
        assert_eq!(stats["total_errors"], 1);
        assert_eq!(stats["by_type"]["generate"]["errors"], 1);
    }

    #[test]
    fn js_parse_int_matches_parse_int_prefix() {
        assert_eq!(js_parse_int("10abc"), Some(10));
        assert_eq!(js_parse_int("abc"), None);
        assert_eq!(js_parse_int("0"), Some(0));
        assert_eq!(js_parse_int("-5"), Some(-5));
    }

    #[test]
    fn settings_validation_matches_ts_format() {
        let mut input = Map::new();
        input.insert("watch".into(), json!({"debounceMs": 50}));
        input.insert("auto_update_check_interval_hours".into(), json!(-1));
        let errors = validate_config_update(&input);
        assert!(errors
            .iter()
            .any(|e| e.starts_with("watch.debounceMs: ") && e.contains("Too small")));
        assert!(errors.iter().any(
            |e| e.starts_with("auto_update_check_interval_hours: ") && e.contains("Too small")
        ));
        let mut ok = Map::new();
        ok.insert("unknown_section".into(), json!({"whatever": 1}));
        ok.insert("ai".into(), json!(null));
        assert!(validate_config_update(&ok).is_empty());
    }
}
