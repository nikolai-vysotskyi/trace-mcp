// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon state, project runtime bookkeeping and the `serve-http` lifecycle.
//!
//! Lifecycle (matches `src/cli.ts` `serve-http` at MVP scope):
//! 1. validate bind host (loopback trust boundary),
//! 2. bind the TCP listener and write `daemon.pid`,
//! 3. answer `/health` immediately (`status: "starting"` until bootstrap),
//! 4. asynchronously register cwd (when it has root markers) and load/index
//!    every registered project,
//! 5. graceful shutdown: stop accepting, close SSE, wait for in-flight
//!    handlers/reindex jobs (2 s grace), release DB holders, remove pid file.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use trace_core::{normalize_abs, project_hash};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;

use crate::events::EventBus;
use crate::http::{self, HttpRequest, HttpResponse};
use crate::locks::{
    acquire_lock, announce_db_holder, write_daemon_pid_file, DaemonPidFile, DbHolderGuard,
};
use crate::mcp;
use crate::registry::{db_path_for, has_root_markers, is_dangerous_root, RegistryStore};
use crate::time::{iso8601_now, now_ms};

/// Default daemon port (`DEFAULT_DAEMON_PORT` in `src/global.ts`).
pub const DEFAULT_DAEMON_PORT: u16 = 3741;
/// How long shutdown waits for in-flight requests / background jobs.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Default daemon port: `$TRACE_MCP_DAEMON_PORT` when it parses as u16, else 3741.
pub fn default_daemon_port() -> u16 {
    std::env::var("TRACE_MCP_DAEMON_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_DAEMON_PORT)
}

/// Loopback allow-list mirroring `src/daemon/bind-host.ts`.
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    let h = trimmed.trim_start_matches('[').trim_end_matches(']');
    if h.is_empty() || h == "localhost" || h == "::1" {
        return true;
    }
    let v4 = h.strip_prefix("::ffff:").unwrap_or(h);
    let parts: Vec<&str> = v4.split('.').collect();
    parts.len() == 4
        && parts[0] == "127"
        && parts[1..]
            .iter()
            .all(|p| !p.is_empty() && p.parse::<u8>().is_ok())
}

/// `None` when the bind is allowed; otherwise the operator-facing refusal.
pub fn check_bind_host(host: &str, allow_remote: bool) -> Option<String> {
    if is_loopback_host(host) || allow_remote {
        return None;
    }
    Some(format!(
        "Refusing to bind --host {host}: the trace-mcp daemon is unauthenticated. \
         Anyone able to reach a non-loopback address could index and read arbitrary \
         directories on this machine. Pass --allow-remote if that is what you intend, \
         and put your own authentication in front of the port."
    ))
}

/// Daemon startup/configuration errors.
#[derive(Debug)]
pub enum DaemonError {
    BindRefused(String),
    BindAddrInUse(String),
    Bind(String),
    Io(std::io::Error),
    Other(String),
}

impl DaemonError {
    /// Process exit code for CLI (`0` never produced for errors; EADDRINUSE → 2).
    pub fn exit_code(&self) -> i32 {
        match self {
            DaemonError::BindAddrInUse(_) => 2,
            _ => 1,
        }
    }
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DaemonError::BindRefused(msg) | DaemonError::Bind(msg) | DaemonError::Other(msg) => {
                f.write_str(msg)
            }
            DaemonError::BindAddrInUse(msg) => f.write_str(msg),
            DaemonError::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<std::io::Error> for DaemonError {
    fn from(err: std::io::Error) -> Self {
        DaemonError::Io(err)
    }
}

/// Configuration for [`Daemon::start`]. `port = 0` asks the OS for an ephemeral
/// port (tests); [`Daemon::local_addr`] reports the actual bound address.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub allow_remote: bool,
    pub preset: Option<String>,
    /// Auto-register `current_dir()` at bootstrap when it has root markers.
    /// `true` for the CLI; tests disable it to stay isolated from cwd.
    pub add_cwd_project: bool,
    /// Test hook: hold `status: "starting"` for this long before bootstrap.
    pub bootstrap_delay: Option<Duration>,
    pub sse_ping_interval: Duration,
    pub session_idle_ttl: Duration,
    pub session_sweep_interval: Duration,
    /// How long `DELETE /api/projects` waits for an in-flight load/reindex
    /// before answering `503` (default 2 s, matching the TS stop drain).
    pub reindex_drain_timeout: Duration,
}

impl DaemonConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: normalize_abs(&data_dir.into()),
            host: "127.0.0.1".to_string(),
            port: default_daemon_port(),
            allow_remote: false,
            preset: None,
            add_cwd_project: true,
            bootstrap_delay: None,
            sse_ping_interval: Duration::from_secs(30),
            session_idle_ttl: Duration::from_secs(60 * 60),
            session_sweep_interval: Duration::from_secs(5 * 60),
            reindex_drain_timeout: Duration::from_secs(2),
        }
    }
}

// ── Project runtime ──────────────────────────────────────────────────────

/// Managed project lifecycle status (`'starting' | 'indexing' | 'ready' |
/// 'error'` in `src/daemon/project-manager.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectStatus {
    Starting,
    Indexing,
    Ready,
    Error(String),
}

impl ProjectStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProjectStatus::Starting => "starting",
            ProjectStatus::Indexing => "indexing",
            ProjectStatus::Ready => "ready",
            ProjectStatus::Error(_) => "error",
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            ProjectStatus::Error(message) => Some(message),
            _ => None,
        }
    }

    pub(crate) fn is_settled(&self) -> bool {
        !matches!(self, ProjectStatus::Starting | ProjectStatus::Indexing)
    }
}

/// Resident project state: DB path, lifecycle status, reindex serialization
/// gate and the live DB holder marker.
pub struct ProjectRuntime {
    pub root: String,
    pub db_path: PathBuf,
    status: Mutex<ProjectStatus>,
    status_cv: Condvar,
    pub reindex_gate: Mutex<()>,
    holder: Mutex<Option<DbHolderGuard>>,
    /// Bumped on every status transition so retry callers can tell whether
    /// another caller already performed the load attempt.
    revision: AtomicU64,
}

impl ProjectRuntime {
    fn new(root: String, db_path: PathBuf) -> Self {
        Self {
            root,
            db_path,
            status: Mutex::new(ProjectStatus::Starting),
            status_cv: Condvar::new(),
            reindex_gate: Mutex::new(()),
            holder: Mutex::new(None),
            revision: AtomicU64::new(0),
        }
    }

    pub fn status(&self) -> ProjectStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn status_and_revision(&self) -> (ProjectStatus, u64) {
        let guard = self.status.lock().unwrap_or_else(|e| e.into_inner());
        (guard.clone(), self.revision.load(Ordering::SeqCst))
    }

    pub(crate) fn set_status(&self, status: ProjectStatus) {
        let mut guard = self.status.lock().unwrap_or_else(|e| e.into_inner());
        *guard = status;
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.status_cv.notify_all();
    }

    /// Wait until the project leaves `starting`/`indexing` (or shutdown starts).
    pub fn wait_settled(&self, shutting_down: &AtomicBool) -> ProjectStatus {
        loop {
            let guard = self.status.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_settled() || shutting_down.load(Ordering::SeqCst) {
                return guard.clone();
            }
            let (guard, _) = self
                .status_cv
                .wait_timeout(guard, Duration::from_millis(25))
                .unwrap_or_else(|e| e.into_inner());
            if guard.is_settled() || shutting_down.load(Ordering::SeqCst) {
                return guard.clone();
            }
        }
    }

    fn set_holder(&self, guard: DbHolderGuard) {
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard);
    }

    pub fn release_holder(&self) {
        self.holder.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

// ── Clients & sessions ───────────────────────────────────────────────────

/// Tracked MCP client row (`GET /api/clients`).
#[derive(Debug, Clone, Serialize)]
pub struct ClientEntry {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub project: String,
    pub transport: String,
    #[serde(rename = "connectedAt")]
    pub connected_at: String,
    #[serde(rename = "lastSeen")]
    pub last_seen: String,
}

/// One Streamable-HTTP MCP session bound to a project and a [`Server`].
pub struct Session {
    pub id: String,
    pub project_root: String,
    pub client_id: String,
    /// `trace-mcp::Server` owns a rusqlite connection (`Send`, not `Sync`).
    pub server: Mutex<Server>,
    /// `?surface=full` — stdio-proxy sessions apply their preset client-side.
    pub full_surface: bool,
    /// `?preset=<name>` — client preset hint recorded on the session.
    pub preset: Option<String>,
    /// `?worktree=<path>` — linked-worktree hint (branch index post-MVP).
    pub worktree: Option<String>,
    pub(crate) last_seen_ms: AtomicU64,
}

impl Session {
    pub fn touch(&self) {
        self.last_seen_ms.store(now_ms(), Ordering::SeqCst);
    }

    pub fn last_seen_ms(&self) -> u64 {
        self.last_seen_ms.load(Ordering::SeqCst)
    }
}

// ── Active request counter (graceful shutdown) ───────────────────────────

pub(crate) struct ActiveCounter {
    count: Mutex<usize>,
    cv: Condvar,
}

impl ActiveCounter {
    fn new() -> Self {
        Self {
            count: Mutex::new(0),
            cv: Condvar::new(),
        }
    }

    fn enter(self: &Arc<Self>) -> ActiveGuard {
        *self.count.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        ActiveGuard {
            counter: Arc::clone(self),
        }
    }

    fn wait_zero(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self.count.lock().unwrap_or_else(|e| e.into_inner());
        while *guard > 0 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .cv
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
        true
    }
}

struct ActiveGuard {
    counter: Arc<ActiveCounter>,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let mut guard = self.counter.count.lock().unwrap_or_else(|e| e.into_inner());
        *guard = guard.saturating_sub(1);
        self.counter.cv.notify_all();
    }
}

// ── Per-IP rate limiter ──────────────────────────────────────────────────

/// Per-IP token bucket (`RATE_LIMIT=2000` per 60 s, loopback exempt; max
/// 10 000 buckets; expired buckets evicted first, then new IPs rejected).
pub struct RateLimiter {
    buckets: Mutex<HashMap<String, RateBucket>>,
    window_ms: u64,
    limit: u32,
    max_buckets: usize,
}

#[derive(Debug, Clone, Copy)]
struct RateBucket {
    count: u32,
    reset_at: u64,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            window_ms: 60_000,
            limit: 2_000,
            max_buckets: 10_000,
        }
    }

    #[cfg(test)]
    fn with_limits(window_ms: u64, limit: u32, max_buckets: usize) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            window_ms,
            limit,
            max_buckets,
        }
    }

    /// True when the request is allowed (and consumes one token).
    pub fn allow(&self, ip: &str, now: u64) -> bool {
        if is_localhost_ip(ip) {
            return true;
        }
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bucket) = buckets.get_mut(ip) {
            if now >= bucket.reset_at {
                bucket.count = 1;
                bucket.reset_at = now + self.window_ms;
                return true;
            }
            if bucket.count < self.limit {
                bucket.count += 1;
                return true;
            }
            return false;
        }
        if buckets.len() >= self.max_buckets {
            buckets.retain(|_, bucket| bucket.reset_at > now);
            if buckets.len() >= self.max_buckets {
                return false;
            }
        }
        buckets.insert(
            ip.to_string(),
            RateBucket {
                count: 1,
                reset_at: now + self.window_ms,
            },
        );
        true
    }

    #[cfg(test)]
    fn bucket_count(&self) -> usize {
        self.buckets.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

fn is_localhost_ip(ip: &str) -> bool {
    matches!(
        ip,
        "127.0.0.1" | "::1" | "::ffff:127.0.0.1" | "localhost" | "unknown"
    )
}

// ── Shared daemon state ──────────────────────────────────────────────────

pub(crate) struct State {
    pub(crate) config: DaemonConfig,
    pub(crate) registry: RegistryStore,
    pub(crate) runtimes: RwLock<HashMap<String, Arc<ProjectRuntime>>>,
    pub(crate) sessions: Mutex<HashMap<String, Arc<Session>>>,
    pub(crate) clients: Mutex<Vec<ClientEntry>>,
    pub(crate) events: EventBus,
    pub(crate) shutting_down: AtomicBool,
    pub(crate) startup_complete: AtomicBool,
    pub(crate) started_at: Instant,
    pub(crate) local_addr: SocketAddr,
    pub(crate) active: Arc<ActiveCounter>,
    pub(crate) rate: RateLimiter,
    daemon_pid: Mutex<Option<DaemonPidFile>>,
    sweep_last: Mutex<Instant>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
    bootstrap_thread: Mutex<Option<JoinHandle<()>>>,
    /// Roots with an in-progress `DELETE /api/projects` (tombstone for the
    /// whole handler incl. response write). New registration/loads for these
    /// roots are refused until deletion finishes so a replacement runtime
    /// cannot race artifact cleanup.
    deleting: Mutex<HashSet<String>>,
}

/// RAII tombstone for one project deletion; clears on drop.
pub(crate) struct DeletingGuard {
    state: Arc<State>,
    root: String,
}

impl Drop for DeletingGuard {
    fn drop(&mut self) {
        self.state
            .deleting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.root);
    }
}

impl State {
    fn new(
        config: DaemonConfig,
        registry: RegistryStore,
        local_addr: SocketAddr,
        daemon_pid: Option<DaemonPidFile>,
    ) -> Self {
        Self {
            config,
            registry,
            runtimes: RwLock::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            clients: Mutex::new(Vec::new()),
            events: EventBus::new(),
            shutting_down: AtomicBool::new(false),
            startup_complete: AtomicBool::new(false),
            started_at: Instant::now(),
            local_addr,
            active: Arc::new(ActiveCounter::new()),
            rate: RateLimiter::new(),
            daemon_pid: Mutex::new(daemon_pid),
            sweep_last: Mutex::new(Instant::now()),
            accept_thread: Mutex::new(None),
            bootstrap_thread: Mutex::new(None),
            deleting: Mutex::new(HashSet::new()),
        }
    }

    pub(crate) fn shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub(crate) fn default_db_path(&self, root: &str) -> PathBuf {
        db_path_for(&self.config.data_dir, root)
    }

    pub(crate) fn db_path_for_root(&self, root: &str) -> PathBuf {
        match self.registry.get(root) {
            Some(entry) => normalize_abs(Path::new(&entry.db_path)),
            None => self.default_db_path(root),
        }
    }

    /// Normalised runtime key for `root`, resolving registry aliases.
    fn effective_root(&self, root: &str) -> String {
        match self.registry.get(root) {
            Some(entry) => entry.root,
            None => normalize_abs(Path::new(root))
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// Look up a resident runtime by root or filesystem alias.
    pub(crate) fn runtime_by_root(&self, root: &str) -> Option<Arc<ProjectRuntime>> {
        let effective = self.effective_root(root);
        {
            let map = self.runtimes.read().unwrap_or_else(|e| e.into_inner());
            if let Some(rt) = map.get(&effective) {
                return Some(Arc::clone(rt));
            }
        }
        let abs = normalize_abs(Path::new(root));
        let real = fs::canonicalize(&abs).ok()?;
        let map = self.runtimes.read().unwrap_or_else(|e| e.into_inner());
        map.values()
            .find(|rt| {
                fs::canonicalize(&rt.root)
                    .map(|entry_real| entry_real == real)
                    .unwrap_or(false)
            })
            .cloned()
    }

    /// Snapshot of resident runtimes, sorted by root for deterministic output.
    pub(crate) fn runtime_snapshot(&self) -> Vec<Arc<ProjectRuntime>> {
        let map = self.runtimes.read().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<Arc<ProjectRuntime>> = map.values().cloned().collect();
        list.sort_by(|a, b| a.root.cmp(&b.root));
        list
    }

    /// Remove `runtime` from the resident map only if it is still the mapped
    /// instance for its root (never evicts a newer replacement).
    pub(crate) fn remove_runtime_if_current(
        &self,
        root: &str,
        runtime: &Arc<ProjectRuntime>,
    ) -> bool {
        let mut map = self.runtimes.write().unwrap_or_else(|e| e.into_inner());
        let key = map
            .iter()
            .find(|(_, current)| {
                Arc::ptr_eq(current, runtime)
                    && (current.root == root || current.root == runtime.root)
            })
            .map(|(key, _)| key.clone());
        key.and_then(|key| map.remove(&key)).is_some()
    }

    /// True when `root` (or its alias) is inside an in-progress deletion.
    pub(crate) fn is_project_deleting(&self, root: &str) -> bool {
        let target = normalize_abs(Path::new(root));
        let target_str = target.to_string_lossy().into_owned();
        let target_real = fs::canonicalize(&target).ok();
        let guard = self.deleting.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().any(|marked| {
            if marked == &target_str {
                return true;
            }
            let marked_path = Path::new(marked);
            if marked_path == target.as_path() {
                return true;
            }
            match (&target_real, fs::canonicalize(marked_path).ok()) {
                (Some(target_real), Some(marked_real)) => target_real == &marked_real,
                _ => false,
            }
        })
    }

    /// Start a project deletion tombstone (cleared when the guard drops).
    pub(crate) fn begin_project_delete(self: &Arc<Self>, root: &str) -> DeletingGuard {
        let key = self.effective_root(root);
        self.deleting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone());
        DeletingGuard {
            state: Arc::clone(self),
            root: key,
        }
    }

    pub(crate) fn broadcast_project_status(&self, root: &str, status: &str, error: Option<&str>) {
        self.events
            .broadcast(&project_status_event(root, status, error, None));
    }

    /// True when `runtime` is still the resident runtime for `root`.
    pub(crate) fn runtime_is_current(&self, root: &str, runtime: &Arc<ProjectRuntime>) -> bool {
        self.runtime_by_root(root)
            .map(|current| Arc::ptr_eq(&current, runtime))
            .unwrap_or(false)
    }

    /// Load (or join/re-attempt the load of) a registered project.
    ///
    /// All writers that touch the project DB (initial load, full reindex,
    /// reindex-file, deletion) serialize on `runtime.reindex_gate`. The
    /// creator acquires the gate before re-checking registration/membership
    /// so a concurrent `DELETE` cannot remove artifacts underneath it. A
    /// runtime settled in `Error` is re-attempted (single-flight via the
    /// status revision) instead of being joined forever.
    pub(crate) fn load_project(self: &Arc<Self>, root: &str) -> Arc<ProjectRuntime> {
        let effective = self.effective_root(root);
        if self.is_project_deleting(&effective) {
            if let Some(existing) = self.runtime_by_root(&effective) {
                existing.set_status(ProjectStatus::Error("project is being removed".into()));
                return existing;
            }
            let db_path = self.db_path_for_root(&effective);
            let rt = Arc::new(ProjectRuntime::new(effective.clone(), db_path));
            rt.set_status(ProjectStatus::Error("project is being removed".into()));
            return rt;
        }
        let (runtime, created) = {
            let mut map = self.runtimes.write().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&effective) {
                (Arc::clone(existing), false)
            } else {
                let db_path = self.db_path_for_root(&effective);
                let rt = Arc::new(ProjectRuntime::new(effective.clone(), db_path));
                map.insert(effective.clone(), Arc::clone(&rt));
                (rt, true)
            }
        };
        if created {
            {
                let _gate = runtime
                    .reindex_gate
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.perform_load_locked(&runtime);
            }
            return runtime;
        }
        loop {
            let (status, revision) = runtime.status_and_revision();
            match status {
                ProjectStatus::Starting | ProjectStatus::Indexing => {
                    let settled = runtime.wait_settled(&self.shutting_down);
                    if settled.is_settled() || self.shutting_down() {
                        return runtime;
                    }
                }
                ProjectStatus::Ready => return runtime,
                ProjectStatus::Error(_) => {
                    {
                        let _gate = runtime
                            .reindex_gate
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let (current_status, current_revision) = runtime.status_and_revision();
                        if current_revision == revision
                            && matches!(current_status, ProjectStatus::Error(_))
                            && self.runtime_is_current(&effective, &runtime)
                            && self.registry.get(&effective).is_some()
                        {
                            self.perform_load_locked(&runtime);
                        }
                    }
                    return runtime;
                }
            }
        }
    }

    /// Run one load/index attempt for `runtime`. The caller must hold
    /// `runtime.reindex_gate`.
    fn perform_load_locked(self: &Arc<Self>, runtime: &Arc<ProjectRuntime>) {
        if self.shutting_down() {
            runtime.set_status(ProjectStatus::Error("daemon is shutting down".into()));
            return;
        }
        if self.is_project_deleting(&runtime.root) {
            runtime.set_status(ProjectStatus::Error("project is being removed".into()));
            return;
        }
        if !self.runtime_is_current(&runtime.root, runtime)
            || self.registry.get(&runtime.root).is_none()
        {
            runtime.set_status(ProjectStatus::Error("project was removed".into()));
            return;
        }
        runtime.set_status(ProjectStatus::Indexing);
        self.broadcast_project_status(&runtime.root, "indexing", None);
        // Drop any marker from a failed attempt before writing the new one.
        runtime.release_holder();
        match announce_db_holder(&runtime.db_path, &runtime.root) {
            Ok(guard) => runtime.set_holder(guard),
            Err(err) => eprintln!(
                "trace-daemon: warning: could not announce DB holder for {}: {err}",
                runtime.root
            ),
        }
        let lock_dir = self.config.data_dir.join("locks");
        let lock_name = format!("{}-reindex", project_hash(&runtime.root));
        let _lock = match acquire_lock(&lock_dir, &lock_name, "load") {
            Ok(lock) => lock,
            Err(err) => {
                let message = format!("initial index lock busy: {}", err.message);
                eprintln!(
                    "trace-daemon: project load failed {}: {message}",
                    runtime.root
                );
                runtime.set_status(ProjectStatus::Error(message.clone()));
                self.broadcast_project_status(&runtime.root, "error", Some(&message));
                return;
            }
        };
        let options = IndexOptions::new(&runtime.root, &runtime.db_path);
        match index_repository(&options) {
            Ok(report) => {
                self.registry
                    .update_last_indexed(&runtime.root, &iso8601_now());
                eprintln!(
                    "trace-daemon: project ready {} ({} files indexed, {} symbols, {} edges)",
                    runtime.root,
                    report.files_indexed,
                    report.symbols_indexed,
                    report.edges_inserted
                );
                runtime.set_status(ProjectStatus::Ready);
                self.broadcast_project_status(&runtime.root, "ready", None);
            }
            Err(err) => {
                let message = err.to_string();
                eprintln!(
                    "trace-daemon: project index failed {}: {message}",
                    runtime.root
                );
                runtime.set_status(ProjectStatus::Error(message.clone()));
                self.broadcast_project_status(&runtime.root, "error", Some(&message));
            }
        }
    }

    /// Spawn a background job tracked by the active counter (shutdown grace).
    pub(crate) fn spawn_bg<F>(self: &Arc<Self>, job: F)
    where
        F: FnOnce(Arc<State>) + Send + 'static,
    {
        let state = Arc::clone(self);
        let guard = self.active.enter();
        let spawned = thread::Builder::new()
            .name("trace-daemon-bg".into())
            .spawn(move || {
                let _guard = guard;
                if !state.shutting_down() {
                    job(state);
                }
            });
        if let Err(err) = spawned {
            eprintln!("trace-daemon: failed to spawn background job: {err}");
        }
    }

    pub(crate) fn clients_list(&self) -> Vec<ClientEntry> {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn clients_put(&self, entry: ClientEntry) {
        let mut guard = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.iter_mut().find(|c| c.id == entry.id) {
            *existing = entry;
        } else {
            guard.push(entry);
        }
    }

    pub(crate) fn clients_remove(&self, id: &str) -> Option<ClientEntry> {
        let mut guard = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        let index = guard.iter().position(|c| c.id == id)?;
        Some(guard.remove(index))
    }

    pub(crate) fn clients_update(
        &self,
        id: &str,
        name: Option<String>,
        touch: bool,
    ) -> Option<ClientEntry> {
        let mut guard = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        let existing = guard.iter_mut().find(|c| c.id == id)?;
        if let Some(name) = name {
            if !name.is_empty() {
                existing.name = Some(name);
            }
        }
        if touch {
            existing.last_seen = iso8601_now();
        }
        Some(existing.clone())
    }

    pub(crate) fn session_get(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    pub(crate) fn session_insert(&self, session: Arc<Session>) {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session.id.clone(), session);
    }

    fn session_remove(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
    }

    pub(crate) fn sessions_snapshot(&self) -> Vec<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Close a session: drop the server, remove its tracked client entry and
    /// broadcast `client_disconnect`.
    pub(crate) fn close_session(&self, id: &str, broadcast: bool) -> Option<Arc<Session>> {
        let session = self.session_remove(id)?;
        let removed_client = self.clients_remove(&session.client_id);
        if broadcast {
            let project = removed_client
                .as_ref()
                .map(|c| c.project.clone())
                .unwrap_or_else(|| session.project_root.clone());
            self.events.broadcast(&json!({
                "type": "client_disconnect",
                "clientId": session.client_id,
                "project": project,
            }));
        }
        Some(session)
    }

    fn maybe_sweep_sessions(self: &Arc<Self>) {
        let now = Instant::now();
        {
            let mut last = self.sweep_last.lock().unwrap_or_else(|e| e.into_inner());
            if now.duration_since(*last) < self.config.session_sweep_interval {
                return;
            }
            *last = now;
        }
        let now_ms = now_ms();
        let ttl_ms = self.config.session_idle_ttl.as_millis() as u64;
        let stale: Vec<String> = self
            .sessions_snapshot()
            .into_iter()
            .filter(|session| now_ms.saturating_sub(session.last_seen_ms()) > ttl_ms)
            .map(|session| session.id.clone())
            .collect();
        for session_id in stale {
            eprintln!("trace-daemon: sweeping stale MCP session {session_id}");
            self.close_session(&session_id, true);
        }
    }
}

/// Build a `project_status` SSE event payload (optional `error` omitted).
pub fn project_status_event(
    root: &str,
    status: &str,
    error: Option<&str>,
    progress: Option<Value>,
) -> Value {
    let mut event = json!({
        "type": "project_status",
        "project": root,
        "status": status,
    });
    if let Some(error) = error {
        event["error"] = json!(error);
    }
    if let Some(progress) = progress {
        event["progress"] = progress;
    }
    event
}

// ── Daemon handle ────────────────────────────────────────────────────────

/// Running HTTP daemon handle. Drop (or call [`Daemon::shutdown`]) stops the
/// listener, drains in-flight work and releases holders/pid file.
pub struct Daemon {
    state: Arc<State>,
}

impl Daemon {
    /// Bind the listener and start serving. Returns after the socket is bound;
    /// project bootstrap runs asynchronously (`/health` reports `starting`).
    pub fn start(config: DaemonConfig) -> Result<Self, DaemonError> {
        if let Some(refusal) = check_bind_host(&config.host, config.allow_remote) {
            return Err(DaemonError::BindRefused(refusal));
        }
        fs::create_dir_all(&config.data_dir)?;
        let listener = bind_listener(&config.host, config.port)?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;
        if !is_loopback_host(&config.host) {
            eprintln!(
                "trace-daemon: warning: bound to non-loopback host {} with --allow-remote. \
                 There is NO authentication on /mcp or /api.",
                config.host
            );
        }
        let registry = RegistryStore::load(&config.data_dir);
        let daemon_pid = match write_daemon_pid_file(&config.data_dir) {
            Ok(guard) => Some(guard),
            Err(err) => {
                eprintln!("trace-daemon: warning: could not write daemon.pid: {err}");
                None
            }
        };
        let state = Arc::new(State::new(config, registry, local_addr, daemon_pid));
        eprintln!(
            "trace-daemon: listening on http://{} (pid {})",
            local_addr,
            std::process::id()
        );

        // Bootstrap thread.
        {
            let boot_state = Arc::clone(&state);
            let handle = thread::Builder::new()
                .name("trace-daemon-bootstrap".into())
                .spawn(move || bootstrap(boot_state))
                .map_err(DaemonError::Io)?;
            *state
                .bootstrap_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(handle);
        }
        // Accept loop thread.
        {
            let accept_state = Arc::clone(&state);
            let handle = thread::Builder::new()
                .name("trace-daemon-accept".into())
                .spawn(move || accept_loop(accept_state, listener))
                .map_err(DaemonError::Io)?;
            *state
                .accept_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(handle);
        }
        Ok(Self { state })
    }

    /// Actual bound socket address (`port()` resolves ephemeral port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.state.local_addr
    }

    /// Actual bound port.
    pub fn port(&self) -> u16 {
        self.state.local_addr.port()
    }

    /// Data directory used by this daemon instance.
    pub fn data_dir(&self) -> &Path {
        &self.state.config.data_dir
    }

    /// Wait until SIGINT/SIGTERM/SIGHUP (or an external shutdown) occurs and
    /// return the reason label.
    pub fn wait_for_shutdown(&self) -> &'static str {
        crate::signals::install_signal_handlers();
        loop {
            if self.state.shutting_down() {
                return "shutdown";
            }
            if let Some(name) = crate::signals::take_shutdown_signal() {
                return name;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Graceful shutdown (idempotent).
    pub fn shutdown(&self, reason: &str) {
        self.state.shutdown(reason);
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.state.shutdown("dropped");
    }
}

impl State {
    fn shutdown(self: &Arc<Self>, reason: &str) {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        eprintln!("trace-daemon: shutting down ({reason})");
        // Wake SSE loops (receivers observe channel disconnect).
        self.events.close();
        // Stop accepting new connections.
        let accept_handle = self
            .accept_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = accept_handle {
            let _ = handle.join();
        }
        // Wait for active request handlers / background jobs / bootstrap
        // within the 2 s grace. Bootstrap is tracked in the active counter, so
        // a long initial index cannot hang shutdown past the grace: if the
        // deadline passes we detach the handle instead of joining unbounded.
        let drained = self.active.wait_zero(SHUTDOWN_GRACE);
        if !drained {
            eprintln!(
                "trace-daemon: shutdown grace elapsed with work still active; \
                 abandoning bootstrap join"
            );
        }
        let bootstrap_handle = self
            .bootstrap_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if drained {
            if let Some(handle) = bootstrap_handle {
                let _ = handle.join();
            }
        } else {
            // Drop the JoinHandle (detaches). The CLI process exits right after
            // shutdown; tests only reach this with tiny fixtures.
            drop(bootstrap_handle);
        }
        // Release DB holders and drop resident runtimes.
        let runtimes: Vec<Arc<ProjectRuntime>> = {
            let mut map = self.runtimes.write().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, runtime)| runtime).collect()
        };
        for runtime in runtimes {
            runtime.release_holder();
        }
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // Remove daemon.pid (guard only unlinks when it still names us).
        self.daemon_pid
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.startup_complete.store(true, Ordering::SeqCst);
        eprintln!("trace-daemon: shutdown complete ({reason})");
    }
}

fn bind_listener(host: &str, port: u16) -> Result<TcpListener, DaemonError> {
    let trimmed = host.trim();
    let bind_host = if trimmed.is_empty() {
        "127.0.0.1"
    } else {
        trimmed.trim_start_matches('[').trim_end_matches(']')
    };
    let addr = if let Ok(ip) = bind_host.parse::<std::net::IpAddr>() {
        SocketAddr::new(ip, port)
    } else {
        (bind_host, port)
            .to_socket_addrs()
            .map_err(|err| DaemonError::Bind(format!("invalid bind host {host}: {err}")))?
            .next()
            .ok_or_else(|| DaemonError::Bind(format!("invalid bind host {host}: no address")))?
    };
    TcpListener::bind(addr).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AddrInUse {
            DaemonError::BindAddrInUse(format!(
                "Cannot bind {host}:{port}: address already in use ({err})"
            ))
        } else {
            DaemonError::Bind(format!("Cannot bind {host}:{port}: {err}"))
        }
    })
}

fn sleep_interruptible(state: &State, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if state.shutting_down() {
            return;
        }
        thread::sleep(
            Duration::from_millis(20).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

fn bootstrap(state: Arc<State>) {
    // Tracked by the active counter so shutdown's grace covers startup work.
    let _active = state.active.enter();
    if let Some(delay) = state.config.bootstrap_delay {
        sleep_interruptible(&state, delay);
    }
    if state.shutting_down() {
        state.startup_complete.store(true, Ordering::SeqCst);
        return;
    }
    // Auto-register cwd when it is a real project root (CLI default, matching TS).
    if state.config.add_cwd_project {
        if let Ok(cwd) = std::env::current_dir() {
            let abs = normalize_abs(&cwd);
            let abs_str = abs.to_string_lossy().into_owned();
            if abs.is_dir()
                && is_dangerous_root(&abs_str, &state.config.data_dir).is_none()
                && has_root_markers(&abs)
                && state.registry.get(&abs_str).is_none()
            {
                let db = state.default_db_path(&abs_str);
                match state
                    .registry
                    .register(&abs_str, db.to_string_lossy().as_ref())
                {
                    Ok(_) => eprintln!("trace-daemon: auto-registered cwd project {abs_str}"),
                    Err(err) => {
                        eprintln!("trace-daemon: auto-register cwd failed for {abs_str}: {err}")
                    }
                }
            }
        }
    }
    let roots: Vec<String> = state
        .registry
        .list()
        .into_iter()
        .map(|entry| entry.root)
        .collect();
    for root in roots {
        if state.shutting_down() {
            break;
        }
        let _ = state.load_project(&root);
    }
    state.startup_complete.store(true, Ordering::SeqCst);
}

fn accept_loop(state: Arc<State>, listener: TcpListener) {
    loop {
        if state.shutting_down() {
            break;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                if state.shutting_down() {
                    let resp =
                        HttpResponse::json(503, &json!({"error": "Daemon is shutting down"}));
                    let mut stream = stream;
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    let _ = http::write_response(&mut stream, &resp);
                    break;
                }
                let _ = stream.set_nonblocking(false);
                let guard = state.active.enter();
                let conn_state = Arc::clone(&state);
                let spawned = thread::Builder::new()
                    .name("trace-daemon-conn".into())
                    .spawn(move || {
                        let _guard = guard;
                        handle_connection(conn_state, stream, peer);
                    });
                if let Err(err) = spawned {
                    eprintln!("trace-daemon: failed to spawn connection thread: {err}");
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                if !state.shutting_down() {
                    eprintln!("trace-daemon: accept failed: {err}");
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        state.maybe_sweep_sessions();
    }
}

fn handle_connection(state: Arc<State>, stream: TcpStream, peer: SocketAddr) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nodelay(true);
    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let continue_stream = writer.try_clone().ok();
    let mut on_continue = move || {
        if let Some(stream) = continue_stream.as_ref() {
            let _ = (&*stream).write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            let _ = (&*stream).flush();
        }
    };
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, stream);
    let request = match http::read_request_with_continue(&mut reader, &mut on_continue) {
        Ok(Some(request)) => request,
        Ok(None) => return,
        Err(http::ReadRequestError::TooLarge) => {
            let resp = HttpResponse::json(413, &json!({"error": "Request body too large"}));
            let _ = http::write_response(&mut writer, &resp);
            return;
        }
        Err(http::ReadRequestError::Invalid(message)) => {
            let resp = HttpResponse::json(400, &json!({"error": message}));
            let _ = http::write_response(&mut writer, &resp);
            return;
        }
        Err(http::ReadRequestError::Io(_)) => return,
    };
    if state.shutting_down() {
        let resp = HttpResponse::json(503, &json!({"error": "Daemon is shutting down"}));
        let _ = http::write_response(&mut writer, &resp);
        return;
    }
    if request.method == "OPTIONS" {
        let _ = http::write_response(&mut writer, &http::preflight_response());
        return;
    }
    let client_ip = peer.ip().to_string();
    if !state.rate.allow(&client_ip, now_ms()) {
        let mut resp = HttpResponse::json(429, &json!({"error": "Too many requests"}));
        resp.set_header("Retry-After", "60");
        let _ = http::write_response(&mut writer, &resp);
        return;
    }
    route(&state, request, &mut writer);
}

fn route(state: &Arc<State>, request: HttpRequest, writer: &mut TcpStream) {
    if request.path == "/mcp" {
        mcp::handle_mcp(state, request, writer);
    } else {
        crate::api::route(state, request, writer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_host_guard_matches_ts() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.4.5.6"));
        assert!(is_loopback_host("::ffff:127.0.0.1"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host(""));
        assert!(!is_loopback_host("0.0.0.0"));
        assert!(!is_loopback_host("192.168.1.10"));
        assert!(!is_loopback_host("127.0.0.256"));
        assert!(check_bind_host("0.0.0.0", true).is_none());
        let refusal = check_bind_host("0.0.0.0", false).unwrap();
        assert!(refusal.contains("Refusing to bind --host 0.0.0.0"));
        assert!(refusal.contains("--allow-remote"));
    }

    #[test]
    fn rate_limiter_bucket_and_exemption() {
        let limiter = RateLimiter::with_limits(1_000, 2, 3);
        // Loopback IPs are always exempt.
        for _ in 0..10 {
            assert!(limiter.allow("127.0.0.1", 100));
            assert!(limiter.allow("::1", 100));
            assert!(limiter.allow("unknown", 100));
        }
        assert_eq!(limiter.bucket_count(), 0);

        let ip = "10.0.0.5";
        assert!(limiter.allow(ip, 100));
        assert!(limiter.allow(ip, 101));
        assert!(!limiter.allow(ip, 102));
        // Window rollover resets the bucket.
        assert!(limiter.allow(ip, 1_100));
        assert!(limiter.allow(ip, 1_101));

        // Bucket cap: evict expired buckets, then reject brand-new IPs.
        assert!(limiter.allow("10.0.0.6", 1_102));
        assert!(limiter.allow("10.0.0.7", 1_103));
        assert_eq!(limiter.bucket_count(), 3);
        // Still full and unexpired → new IP rejected.
        assert!(!limiter.allow("10.0.0.8", 1_104));
        // After the window, expired buckets are evicted and the new IP fits.
        assert!(limiter.allow("10.0.0.8", 5_000));
        assert_eq!(limiter.bucket_count(), 1);
    }

    #[test]
    fn project_status_event_omits_absent_fields() {
        let event = project_status_event("/p", "indexing", None, None);
        let obj = event.as_object().unwrap();
        assert_eq!(obj.len(), 3);
        assert_eq!(obj.get("type").unwrap(), "project_status");
        assert_eq!(obj.get("status").unwrap(), "indexing");
        let event = project_status_event("/p", "error", Some("boom"), None);
        assert_eq!(event["error"], "boom");
        assert!(event.get("progress").is_none());
        let event = project_status_event("/p", "ready", None, Some(json!({"phase": "x"})));
        assert_eq!(event["progress"]["phase"], "x");
    }

    #[test]
    fn config_defaults_and_ephemeral_bind() {
        let cfg = DaemonConfig::new("/tmp/trace-daemon-test");
        assert_eq!(cfg.host, "127.0.0.1");
        assert!(cfg.add_cwd_project);
        assert_eq!(DEFAULT_DAEMON_PORT, 3741);
    }
}
