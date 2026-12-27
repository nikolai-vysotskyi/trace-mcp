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

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::io::RawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type RawFd = i32;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use trace_core::{normalize_abs, project_hash};
use trace_index::{index_paths, index_repository, IndexOptions};
use trace_mcp::Server;

use crate::api_core::{AiRequestTracker, DashboardCache, ReindexStats};
use crate::boundary;
use crate::events::EventBus;
use crate::http::{self, HttpRequest, HttpResponse};
use crate::idle::{self, IdleMonitor, OverCapLatch, ReindexQueue, StallWarnLatch, StatusSentinel};
use crate::locks::{
    acquire_lock, announce_db_holder, write_daemon_pid_file, DaemonPidFile, DbHolderGuard,
};
use crate::mcp;
use crate::memory::{self, HeapGuard, HeapGuardAction};
use crate::registry::{db_path_for, has_root_markers, RegistryStore};
use crate::time::{iso8601_now, now_ms};
use crate::watcher::{self, FileWatcher, WatchOptions};

/// Default daemon port (`DEFAULT_DAEMON_PORT` in `src/global.ts`).
pub const DEFAULT_DAEMON_PORT: u16 = 3741;
/// How long shutdown waits for in-flight requests / background jobs.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// How many finished connection workers stay warm for the next request.
const MAX_IDLE_CONN_WORKERS: usize = 2;
/// How long a warm connection worker waits for another request before exiting.
const CONN_IDLE_KEEPALIVE: Duration = Duration::from_secs(5);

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
        "Refusing to bind --host {host}: a non-loopback bind disables the daemon's loopback Host/Origin checks. \
         Anyone able to reach a non-loopback address could index and read arbitrary directories on this machine, \
         and /mcp would be reachable without the per-install token. Pass --allow-remote if that is what you intend, \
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
    /// User home directory used to locate assistant session logs
    /// (`<home>/.claude/projects`, `<project>/.claw/sessions`) and local
    /// project config. Defaults to `$HOME` / `$USERPROFILE`; tests pin a temp
    /// directory so the host's real home is never read.
    pub home_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub allow_remote: bool,
    pub preset: Option<String>,
    /// Auto-register `current_dir()` at bootstrap when it has root markers.
    /// `true` for the CLI; tests disable it to stay isolated from cwd.
    pub add_cwd_project: bool,
    /// Allow project roots under OS temp/system trees. False for a live
    /// daemon; isolated test harnesses set true so temp fixtures can index.
    pub allow_test_roots: bool,
    /// Test hook: hold `status: "starting"` for this long before bootstrap.
    pub bootstrap_delay: Option<Duration>,
    pub sse_ping_interval: Duration,
    pub session_idle_ttl: Duration,
    pub session_sweep_interval: Duration,
    /// How long `DELETE /api/projects` waits for an in-flight load/reindex
    /// before answering `503` (default 2 s, matching the TS stop drain).
    pub reindex_drain_timeout: Duration,
    /// Watch resident projects for filesystem changes (polling watcher).
    pub watch_enabled: bool,
    /// Debounce window for coalesced watcher change batches (ms).
    pub watch_debounce_ms: u64,
    /// Polling scan cadence for the snapshot watcher (ms).
    pub watch_poll_interval_ms: u64,
    /// Eager-load cap and steady-state LRU ceiling (0 = unlimited).
    pub eager_load_projects: usize,
    /// Project idle-unload TTL in minutes (0 disables the TTL rule).
    pub project_idle_unload_minutes: u64,
    /// Prune registered projects whose root folder no longer exists
    /// (`prune_missing_projects`, default true). Unmounted-volume roots are
    /// always preserved.
    pub prune_missing_projects: bool,
    /// Idle-unload sweep cadence (default 5 minutes).
    pub idle_sweep_interval: Duration,
    /// Self-exit after this long with no clients/sessions/activity
    /// (0 disables, default 15 minutes; disabled under launchd supervision).
    pub idle_exit_timeout: Duration,
    /// Vitals breadcrumb cadence (0 disables, default 60 s).
    pub vitals_interval: Duration,
    /// Heap-pressure guard interval (0 or `heap_guard_enabled=false` disables).
    pub heap_guard_interval: Duration,
    /// Enable the heap-pressure guard (env `TRACE_MCP_HEAP_GUARD=0` disables).
    pub heap_guard_enabled: bool,
    /// No heap-pressure restart before this much uptime has elapsed (startup
    /// grace; default 30 s, tests set zero).
    pub heap_guard_startup_grace: Duration,
    /// Heap ceiling in MB used to resolve default warn/restart thresholds.
    pub heap_limit_mb: u64,
    /// Absolute warn/restart overrides in MB (0 = resolve from env/defaults).
    pub heap_warn_mb: u64,
    pub heap_restart_mb: u64,
    /// Write `status/` heartbeat sentinels for resident projects.
    pub status_sentinels: bool,
    /// Maintenance loop wake cap (tests shrink this).
    pub maintenance_tick: Duration,
    /// `worktree_index` of the global config (branch index for linked worktrees).
    pub worktree_index: crate::worktree_index::WorktreeIndexSettings,
}

fn default_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl DaemonConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = normalize_abs(&data_dir.into());
        let session_idle_ttl = crate::config::resolve_session_idle_ttl(&data_dir);
        let eager_load_projects = crate::config::resolve_eager_load_projects(&data_dir);
        let project_idle_unload_minutes =
            crate::config::resolve_project_idle_unload_minutes(&data_dir);
        let prune_missing_projects = crate::config::resolve_prune_missing_projects(&data_dir);
        let managed_by_launchd = std::env::var("TRACE_MCP_MANAGED_BY").as_deref() == Ok("launchd");
        Self {
            data_dir,
            home_dir: default_home_dir(),
            host: "127.0.0.1".to_string(),
            port: default_daemon_port(),
            allow_remote: false,
            preset: None,
            add_cwd_project: true,
            allow_test_roots: crate::registry::is_test_context(),
            bootstrap_delay: None,
            sse_ping_interval: Duration::from_secs(30),
            // TS `resolveSessionIdleMs`: half of `project_idle_unload_minutes`
            // (default 30 → 15 min), clamped to [5 min, 1 h].
            session_idle_ttl,
            session_sweep_interval: Duration::from_secs(5 * 60),
            reindex_drain_timeout: Duration::from_secs(2),
            watch_enabled: true,
            watch_debounce_ms: watcher::DEFAULT_DEBOUNCE_MS,
            watch_poll_interval_ms: watcher::DEFAULT_POLL_INTERVAL_MS,
            eager_load_projects,
            project_idle_unload_minutes,
            prune_missing_projects,
            idle_sweep_interval: Duration::from_secs(5 * 60),
            idle_exit_timeout: if managed_by_launchd {
                Duration::ZERO
            } else {
                Duration::from_secs(15 * 60)
            },
            vitals_interval: Duration::from_secs(60),
            heap_guard_interval: Duration::from_secs(60),
            heap_guard_enabled: true,
            heap_guard_startup_grace: Duration::from_millis(memory::DEFAULT_HEAP_STARTUP_GRACE_MS),
            heap_limit_mb: memory::DEFAULT_HEAP_LIMIT_MB,
            heap_warn_mb: 0,
            heap_restart_mb: 0,
            status_sentinels: true,
            maintenance_tick: Duration::from_secs(1),
            worktree_index: crate::worktree_index::resolve_worktree_index_settings(
                None,
                std::env::var("TRACE_MCP_WORKTREE_INDEX").ok().as_deref(),
            ),
        }
    }
}

/// Merge result for one project's index/limit settings.
struct ProjectIndexConfig {
    ignored_dirs: Vec<String>,
    max_file_bytes: u64,
    limits: trace_index::RepoLimits,
    /// Advisory thresholds (0 = explicit override, no warning).
    advisory: trace_index::RepoLimits,
    /// Compiled include/exclude/ignore filter shared by preflight, indexing
    /// and the watcher.
    filter: Arc<trace_index::PathFilter>,
    /// Registered descendant project globs (`child/**`) owned elsewhere;
    /// declared multi-root children are omitted.
    descendant_exclude_globs: Vec<String>,
}

impl Default for ProjectIndexConfig {
    fn default() -> Self {
        Self {
            // Mirror `IndexOptions::new()` / the real walker so a config-load
            // fallback still skips dependency and build trees instead of
            // counting them toward the preflight caps.
            ignored_dirs: trace_index::DEFAULT_IGNORED_DIRS
                .iter()
                .map(|dir| (*dir).to_string())
                .collect(),
            max_file_bytes: trace_config::config::DEFAULT_MAX_FILE_SIZE_BYTES,
            limits: trace_index::RepoLimits {
                max_files: trace_config::config::HARD_MAX_FILES,
                max_total_bytes: trace_config::config::HARD_MAX_TOTAL_BYTES,
            },
            advisory: trace_index::RepoLimits {
                max_files: trace_config::config::DEFAULT_MAX_FILES,
                max_total_bytes: trace_config::config::DEFAULT_MAX_TOTAL_BYTES,
            },
            filter: Arc::new(trace_index::PathFilter::default()),
            descendant_exclude_globs: Vec::new(),
        }
    }
}

fn merge_ignored_dirs(config_dirs: Vec<String>) -> Vec<String> {
    let mut merged: Vec<String> = trace_index::DEFAULT_IGNORED_DIRS
        .iter()
        .map(|dir| (*dir).to_string())
        .collect();
    for dir in config_dirs {
        if !merged.contains(&dir) {
            merged.push(dir);
        }
    }
    merged
}

/// Resolve config `children` entries to normalized absolute root paths so they
/// can be compared with registry roots.
fn normalized_child_roots(root: &str, children: &[String]) -> Vec<String> {
    let normalized_root = trace_core::normalize_abs(Path::new(root));
    children
        .iter()
        .map(|child| {
            let raw = Path::new(child);
            let abs = if raw.is_absolute() {
                trace_core::normalize_abs(raw)
            } else {
                trace_core::normalize_abs(&normalized_root.join(raw))
            };
            abs.to_string_lossy().into_owned()
        })
        .collect()
}

/// Build `child/**` ignore globs for every registered project rooted under
/// `root`, excluding declared multi-root children (they are intentionally
/// indexed by the container). A registered descendant nested inside a
/// declared child still yields an ignore glob.
fn descendant_exclude_globs_for(
    root: &str,
    registry_roots: &[String],
    children: &[String],
) -> Vec<String> {
    let normalized_root = trace_core::normalize_abs(Path::new(root));
    let root_str = normalized_root.to_string_lossy().into_owned();
    let declared = normalized_child_roots(root, children);
    let prefix = format!("{}/", root_str.trim_end_matches('/'));
    let mut globs = Vec::new();
    for entry_root in registry_roots {
        let normalized_entry = trace_core::normalize_abs(Path::new(entry_root));
        let entry_str = normalized_entry.to_string_lossy().into_owned();
        if entry_str == root_str || declared.iter().any(|child| child == &entry_str) {
            continue;
        }
        if let Some(rel) = entry_str.strip_prefix(&prefix) {
            let rel = rel.trim_matches('/');
            if !rel.is_empty() {
                globs.push(format!("{rel}/**"));
            }
        }
    }
    globs
}

/// Build the daemon index/watcher config when merged config loading fails.
/// Security limits stay at defaults, but registry-owned descendant exclusions
/// and declared multi-root children are still honored so a broken config file
/// cannot re-enable double-indexing of nested projects.
fn fallback_index_config(
    root: &str,
    registry_roots: &[String],
    registry_children: Vec<String>,
) -> ProjectIndexConfig {
    let descendant_exclude = descendant_exclude_globs_for(root, registry_roots, &registry_children);
    let filter = trace_index::PathFilter::new(
        Path::new(root),
        &trace_index::PathFilterConfig {
            children: registry_children,
            descendant_exclude: descendant_exclude.clone(),
            ..trace_index::PathFilterConfig::default()
        },
    );
    ProjectIndexConfig {
        filter: Arc::new(filter),
        descendant_exclude_globs: descendant_exclude,
        ..ProjectIndexConfig::default()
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
    /// Cooperative cancellation for in-flight walks/index passes (removal
    /// while busy). A fresh runtime starts un-cancelled; `DELETE` sets it so
    /// the gate holder exits promptly instead of blocking deletion.
    pub cancel: trace_index::CancelToken,
    holder: Mutex<Option<DbHolderGuard>>,
    /// Bumped on every status transition so retry callers can tell whether
    /// another caller already performed the load attempt.
    revision: AtomicU64,
    /// Epoch ms of the last request/watcher touch routed to this project
    /// (drives the idle-unload sweep).
    last_accessed_ms: AtomicU64,
    /// Epoch ms the project entered `starting`/`indexing` (0 = not busy);
    /// drives the stalled-indexing warn latch.
    indexing_started_ms: AtomicU64,
    /// Served read-mostly: a known registered subproject (topology.db) with
    /// no `registry.json` row, indexed once for the daemon's lifetime
    /// (`persist: false` in TS). Not restored on restart; re-resolved from
    /// topology.db on the next MCP connect.
    pub read_mostly: bool,
    /// Non-fatal preflight warning when the root exceeded an advisory default
    /// but fit the effective hard cap.
    warning: Mutex<Option<String>>,
}

impl ProjectRuntime {
    fn with_mode(root: String, db_path: PathBuf, read_mostly: bool) -> Self {
        Self {
            root,
            db_path,
            status: Mutex::new(ProjectStatus::Starting),
            status_cv: Condvar::new(),
            reindex_gate: Mutex::new(()),
            cancel: trace_index::CancelToken::new(),
            holder: Mutex::new(None),
            revision: AtomicU64::new(0),
            last_accessed_ms: AtomicU64::new(now_ms()),
            indexing_started_ms: AtomicU64::new(now_ms()),
            read_mostly,
            warning: Mutex::new(None),
        }
    }

    pub fn status(&self) -> ProjectStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Advisory preflight warning for this runtime, if any.
    pub fn warning(&self) -> Option<String> {
        self.warning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn set_warning(&self, warning: Option<String>) {
        *self.warning.lock().unwrap_or_else(|e| e.into_inner()) = warning;
    }

    fn status_and_revision(&self) -> (ProjectStatus, u64) {
        let guard = self.status.lock().unwrap_or_else(|e| e.into_inner());
        (guard.clone(), self.revision.load(Ordering::SeqCst))
    }

    pub(crate) fn set_status(&self, status: ProjectStatus) {
        let mut guard = self.status.lock().unwrap_or_else(|e| e.into_inner());
        match &status {
            ProjectStatus::Starting | ProjectStatus::Indexing => {
                // Arm the stall clock on entering a busy state.
                self.indexing_started_ms
                    .store(now_ms().max(1), Ordering::SeqCst);
            }
            ProjectStatus::Ready | ProjectStatus::Error(_) => {
                self.indexing_started_ms.store(0, Ordering::SeqCst);
            }
        }
        *guard = status;
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.status_cv.notify_all();
    }

    /// Record a request/watcher touch, resetting the idle-unload clock.
    pub fn touch_activity(&self) {
        self.last_accessed_ms.store(now_ms(), Ordering::SeqCst);
    }

    pub fn last_accessed_ms(&self) -> u64 {
        self.last_accessed_ms.load(Ordering::SeqCst)
    }

    /// Epoch ms when the project entered `starting`/`indexing`, if busy.
    pub fn indexing_started_ms(&self) -> Option<u64> {
        let value = self.indexing_started_ms.load(Ordering::SeqCst);
        if value == 0 {
            None
        } else {
            Some(value)
        }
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
    /// Stdio proxy process behind this row; the sweep reaps the row (and its
    /// session) once that process is gone.
    #[serde(skip)]
    pub pid: Option<i64>,
}

/// Keep a client-reported PID only when it is visible from this process, so a
/// PID from another namespace (container) never marks a live client as dead.
pub(crate) fn visible_pid(pid: Option<i64>) -> Option<i64> {
    pid.filter(|pid| crate::session_db::process_is_alive(*pid))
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
    /// `?worktree=<path>` — linked-worktree hint (branch index).
    pub worktree: Option<String>,
    /// Resolved linked-worktree route (feature on + linked worktree/hint).
    pub(crate) worktree_route: Option<crate::worktree_delta::WorktreeLink>,
    /// Canonical project index DB (copied for the branch index).
    pub(crate) canonical_db: PathBuf,
    /// Server-initiated notifications owed to the standalone GET SSE stream.
    pub(crate) notifier: Arc<SessionNotifier>,
    pub(crate) last_seen_ms: AtomicU64,
}

impl Session {
    pub fn touch(&self) {
        self.last_seen_ms.store(now_ms(), Ordering::SeqCst);
    }

    pub fn last_seen_ms(&self) -> u64 {
        self.last_seen_ms.load(Ordering::SeqCst)
    }

    /// Queue a server-initiated JSON-RPC notification for this session's
    /// standalone SSE stream and wake its reader.
    pub(crate) fn push_notification(&self, notification: Value) {
        self.notifier.push(notification);
    }

    /// Wake the standalone GET SSE reader (close/session teardown).
    pub(crate) fn wake_stream(&self) {
        self.notifier.wake();
    }
}

/// Upper bound on server-initiated notifications queued for a session whose
/// standalone SSE stream is not draining yet. Dropping the oldest keeps the
/// queue (and its `Value` payloads) bounded; tool-list updates are coalesced
/// by the client, so the newest notifications are the useful ones.
const SESSION_NOTIFIER_MAX_PENDING: usize = 256;

/// Per-session notification queue + wake pipe shared with a standalone
/// `/mcp` GET SSE stream. Kept separate from [`Session`] so the stream does
/// not pin the session's `Server`/SQLite connection: the reader holds only
/// this small notifier and observes removal from `State::sessions` when woken.
pub(crate) struct SessionNotifier {
    pending: Mutex<Vec<Value>>,
    wake: ShutdownWake,
}

impl SessionNotifier {
    pub(crate) fn new() -> Self {
        Self {
            pending: Mutex::new(Vec::new()),
            wake: ShutdownWake::new(),
        }
    }

    pub(crate) fn push(&self, notification: Value) {
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.len() >= SESSION_NOTIFIER_MAX_PENDING {
                let overflow = pending.len() + 1 - SESSION_NOTIFIER_MAX_PENDING;
                pending.drain(..overflow);
            }
            pending.push(notification);
        }
        self.wake.wake();
    }

    pub(crate) fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn wake(&self) {
        self.wake.wake();
    }

    pub(crate) fn drain(&self) {
        self.wake.drain();
    }

    pub(crate) fn fd(&self) -> Option<RawFd> {
        self.wake.fd()
    }
}

// ── Active request counter (graceful shutdown) ───────────────────────────

pub(crate) struct ActiveCounter {
    count: AtomicUsize,
    waiters: AtomicUsize,
    cv: Condvar,
    wait_lock: Mutex<()>,
}

impl ActiveCounter {
    fn new() -> Self {
        Self {
            count: AtomicUsize::new(0),
            waiters: AtomicUsize::new(0),
            cv: Condvar::new(),
            wait_lock: Mutex::new(()),
        }
    }

    fn enter(self: &Arc<Self>) -> ActiveGuard {
        self.count.fetch_add(1, Ordering::SeqCst);
        ActiveGuard {
            counter: Arc::clone(self),
        }
    }

    fn wait_zero(&self, timeout: Duration) -> bool {
        if self.count.load(Ordering::SeqCst) == 0 {
            return true;
        }
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let deadline = Instant::now() + timeout;
        let mut drained = true;
        let mut guard = self.wait_lock.lock().unwrap_or_else(|e| e.into_inner());
        while self.count.load(Ordering::SeqCst) > 0 {
            let now = Instant::now();
            if now >= deadline {
                drained = false;
                break;
            }
            let (next, _) = self
                .cv
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
        drop(guard);
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        drained
    }
}

struct ActiveGuard {
    counter: Arc<ActiveCounter>,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        if self.counter.count.fetch_sub(1, Ordering::SeqCst) == 1 {
            // Normal request completion is lock-free; only lock when a
            // shutdown waiter actually needs a wake-up.
            if self.counter.waiters.load(Ordering::SeqCst) > 0 {
                let _guard = self
                    .counter
                    .wait_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.counter.cv.notify_all();
            }
        }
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
    #[cfg(test)]
    pub fn allow(&self, ip: &str, now: u64) -> bool {
        if is_localhost_ip(ip) {
            return true;
        }
        self.allow_remote(ip, now)
    }

    /// IP-typed entry point avoiding a per-request String allocation for
    /// loopback peers (the common local case).
    pub fn allow_ip(&self, ip: IpAddr, now: u64) -> bool {
        match ip {
            IpAddr::V4(v4) if v4 == Ipv4Addr::LOCALHOST => true,
            IpAddr::V6(v6)
                if v6 == Ipv6Addr::LOCALHOST
                    || v6.to_ipv4_mapped() == Some(Ipv4Addr::LOCALHOST) =>
            {
                true
            }
            other => self.allow_remote(&other.to_string(), now),
        }
    }

    fn allow_remote(&self, ip: &str, now: u64) -> bool {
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

    /// Number of live rate-limit buckets (diagnostics / memory report).
    pub(crate) fn len(&self) -> usize {
        self.buckets.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

#[cfg(test)]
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
    /// Persisted quarantine (`<data_dir>/quarantine.json`): oversized roots
    /// and heap-pressure cooldowns excluded from automatic loads.
    pub(crate) quarantine: crate::quarantine::QuarantineStore,
    pub(crate) runtimes: RwLock<HashMap<String, Arc<ProjectRuntime>>>,
    pub(crate) sessions: RwLock<HashMap<String, Arc<Session>>>,
    pub(crate) clients: Mutex<Vec<ClientEntry>>,
    pub(crate) events: EventBus,
    pub(crate) shutting_down: AtomicBool,
    pub(crate) startup_complete: AtomicBool,
    pub(crate) started_at: Instant,
    pub(crate) local_addr: SocketAddr,
    pub(crate) active: Arc<ActiveCounter>,
    pub(crate) rate: RateLimiter,
    /// Daemon-global unresolvable-resolution telemetry (`resolution-telemetry.ts`).
    pub(crate) telemetry: crate::telemetry::ResolutionTelemetry,
    /// In-memory reindex telemetry (`GET /api/stats`).
    pub(crate) reindex_stats: Mutex<ReindexStats>,
    /// Per-install bearer token for state-changing `/api/*` calls.
    pub(crate) daemon_token: String,
    /// Recent AI requests (`GET /api/ai/activity`).
    pub(crate) ai_tracker: Mutex<AiRequestTracker>,
    /// Dashboard health cache (`GET /api/dashboard/projects`).
    pub(crate) dashboard: Mutex<DashboardCache>,
    daemon_pid: Mutex<Option<DaemonPidFile>>,
    /// Monotonic milliseconds since `started_at` of the last session sweep.
    sweep_last_ms: AtomicU64,
    /// Unix milliseconds of the last orphaned session-DB sweep (hourly janitor).
    session_db_sweep_last_ms: AtomicU64,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
    bootstrap_thread: Mutex<Option<JoinHandle<()>>>,
    /// Roots with an in-progress `DELETE /api/projects` (tombstone for the
    /// whole handler incl. response write). New registration/loads for these
    /// roots are refused until deletion finishes so a replacement runtime
    /// cannot race artifact cleanup.
    deleting: Mutex<HashSet<String>>,
    deleting_active: AtomicBool,
    /// Reusable connection workers (idle keepalive + dynamic growth).
    conn_pool: ConnPool,
    /// Shutdown wake pipe so the accept loop and SSE readers sleep instead of
    /// polling while the daemon is idle.
    wake: ShutdownWake,
    /// Resident project watchers keyed by root.
    watchers: Mutex<HashMap<String, FileWatcher>>,
    /// Per-resident-project status sentinels (heartbeat).
    sentinels: Mutex<HashMap<String, SentinelEntry>>,
    /// Pending queued reindex-file batches keyed by root.
    reindex_queues: Mutex<HashMap<String, ReindexDrain>>,
    /// Last daemon-wide activity epoch ms (drives idle self-exit).
    last_activity_ms: AtomicU64,
    /// Over-ceiling warning latch for the idle sweep.
    over_cap_latch: Mutex<OverCapLatch>,
    /// Stalled-indexing warning latch.
    stall_latch: Mutex<StallWarnLatch>,
    /// Idle-exit monitor state.
    idle_monitor: Mutex<IdleMonitor>,
    /// Heap-pressure guard state.
    heap_guard: Mutex<HeapGuard>,
    heap_guard_enabled: bool,
    /// Eligibility breakdown from the most recent idle sweep.
    last_sweep_eligibility: Mutex<idle::SweepEligibility>,
    /// Maintenance loop (vitals, heap guard, sentinels, idle sweep/exit).
    maintenance_thread: Mutex<Option<JoinHandle<()>>>,
    last_sweep_tick_ms: AtomicU64,
    last_vitals_ms: AtomicU64,
    last_heap_tick_ms: AtomicU64,
    last_orphan_sweep_ms: AtomicU64,
    /// Unix ms of the last list-triggered missing-root prune (0 = none yet).
    last_missing_prune_ms: AtomicU64,
    /// Branch-index manager for linked git worktrees.
    pub(crate) worktree_index: Arc<crate::worktree_index::WorktreeIndexManager>,
}

struct ConnJob {
    stream: TcpStream,
    peer: SocketAddr,
    _guard: ActiveGuard,
}

struct ConnPoolState {
    queue: VecDeque<ConnJob>,
    idle: usize,
    workers: usize,
}

/// One resident project's heartbeat sentinel and its last flush time.
struct SentinelEntry {
    sentinel: StatusSentinel,
    last_flush_ms: u64,
}

/// Per-project queued reindex-file state.
struct ReindexDrain {
    queue: ReindexQueue,
    draining: bool,
}

struct ConnPool {
    state: Mutex<ConnPoolState>,
    cv: Condvar,
}

struct ShutdownWake {
    #[cfg(unix)]
    read: UnixStream,
    #[cfg(unix)]
    write: UnixStream,
}

impl ShutdownWake {
    fn new() -> Self {
        #[cfg(unix)]
        {
            let (read, write) = UnixStream::pair().expect("create daemon wake pipe");
            let _ = read.set_nonblocking(true);
            let _ = write.set_nonblocking(true);
            Self { read, write }
        }
        #[cfg(not(unix))]
        {
            Self {}
        }
    }

    fn wake(&self) {
        #[cfg(unix)]
        {
            use std::io::Write as _;
            let mut write = &self.write;
            let _ = write.write(&[1u8]);
        }
    }

    /// Consume pending wake bytes so a reused level-triggered poll does not
    /// spin on an already-readable pipe.
    fn drain(&self) {
        #[cfg(unix)]
        {
            use std::io::Read as _;
            let mut read = &self.read;
            let mut buf = [0u8; 64];
            loop {
                match read.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
        }
    }

    fn fd(&self) -> Option<RawFd> {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            Some(self.read.as_raw_fd())
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// RAII tombstone for one project deletion; clears on drop.
pub(crate) struct DeletingGuard {
    state: Arc<State>,
    root: String,
}

impl Drop for DeletingGuard {
    fn drop(&mut self) {
        let mut guard = self
            .state
            .deleting
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.root);
        self.state
            .deleting_active
            .store(!guard.is_empty(), Ordering::Release);
    }
}

impl State {
    fn new(
        config: DaemonConfig,
        registry: RegistryStore,
        local_addr: SocketAddr,
        daemon_pid: Option<DaemonPidFile>,
        daemon_token: String,
    ) -> Self {
        let (mut thresholds, env_enabled) =
            memory::resolve_heap_thresholds(|key| std::env::var(key).ok(), config.heap_limit_mb);
        if config.heap_warn_mb > 0 {
            thresholds.warn_mb = config.heap_warn_mb;
        }
        if config.heap_restart_mb > 0 {
            thresholds.restart_mb = config.heap_restart_mb;
        }
        thresholds.restart_mb = thresholds
            .restart_mb
            .max(thresholds.warn_mb.saturating_add(1));
        let heap_guard_enabled = config.heap_guard_enabled
            && env_enabled
            && config.heap_guard_interval > Duration::ZERO
            && thresholds.warn_mb != u64::MAX;
        let idle_exit_ms = config.idle_exit_timeout.as_millis() as u64;
        let worktree_index = Arc::new(crate::worktree_index::WorktreeIndexManager::new(
            config.worktree_index.clone(),
            config.data_dir.join("index").join("worktrees"),
            env!("CARGO_PKG_VERSION"),
        ));
        let quarantine = crate::quarantine::QuarantineStore::load(&config.data_dir);
        Self {
            config,
            registry,
            quarantine,
            runtimes: RwLock::new(HashMap::new()),
            sessions: RwLock::new(HashMap::new()),
            clients: Mutex::new(Vec::new()),
            events: EventBus::new(),
            shutting_down: AtomicBool::new(false),
            startup_complete: AtomicBool::new(false),
            started_at: Instant::now(),
            local_addr,
            active: Arc::new(ActiveCounter::new()),
            rate: RateLimiter::new(),
            telemetry: crate::telemetry::ResolutionTelemetry::new(),
            reindex_stats: Mutex::new(ReindexStats::new()),
            daemon_token,
            ai_tracker: Mutex::new(AiRequestTracker::new()),
            dashboard: Mutex::new(DashboardCache::new()),
            daemon_pid: Mutex::new(daemon_pid),
            sweep_last_ms: AtomicU64::new(0),
            session_db_sweep_last_ms: AtomicU64::new(now_ms()),
            accept_thread: Mutex::new(None),
            bootstrap_thread: Mutex::new(None),
            deleting: Mutex::new(HashSet::new()),
            deleting_active: AtomicBool::new(false),
            conn_pool: ConnPool {
                state: Mutex::new(ConnPoolState {
                    queue: VecDeque::new(),
                    idle: 0,
                    workers: 0,
                }),
                cv: Condvar::new(),
            },
            wake: ShutdownWake::new(),
            watchers: Mutex::new(HashMap::new()),
            sentinels: Mutex::new(HashMap::new()),
            reindex_queues: Mutex::new(HashMap::new()),
            last_activity_ms: AtomicU64::new(now_ms()),
            over_cap_latch: Mutex::new(OverCapLatch::default()),
            stall_latch: Mutex::new(StallWarnLatch::default()),
            idle_monitor: Mutex::new(IdleMonitor::new(idle_exit_ms)),
            heap_guard: Mutex::new(HeapGuard::new(thresholds)),
            heap_guard_enabled,
            last_sweep_eligibility: Mutex::new(idle::SweepEligibility::default()),
            maintenance_thread: Mutex::new(None),
            last_sweep_tick_ms: AtomicU64::new(now_ms()),
            last_vitals_ms: AtomicU64::new(now_ms()),
            last_heap_tick_ms: AtomicU64::new(now_ms()),
            last_orphan_sweep_ms: AtomicU64::new(0),
            last_missing_prune_ms: AtomicU64::new(0),
            worktree_index,
        }
    }

    pub(crate) fn shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub(crate) fn default_db_path(&self, root: &str) -> PathBuf {
        db_path_for(&self.config.data_dir, root)
    }

    pub(crate) fn db_path_for_root(&self, root: &str) -> PathBuf {
        match self.registry.db_path_for(root) {
            Some(db_path) => db_path,
            None => self.default_db_path(root),
        }
    }

    /// Dangerous-root guard bound to this daemon's test-context setting.
    pub(crate) fn dangerous_root_reason(&self, root: &str) -> Option<&'static str> {
        crate::registry::is_dangerous_root_for(
            root,
            &self.config.data_dir,
            self.config.allow_test_roots,
        )
    }

    /// Why `root` must not be auto-selected / auto-loaded, if anything.
    pub(crate) fn auto_load_block_reason(&self, root: &str) -> Option<String> {
        if let Some(reason) = self.dangerous_root_reason(root) {
            return Some(format!("dangerous project root: {reason}"));
        }
        self.quarantine.get(root).map(|entry| entry.message)
    }

    /// Declared multi-root children recorded on this root's registry entry
    /// (TS stores `children` in the entry's extra fields).
    fn registry_children_for(&self, root: &str) -> Vec<String> {
        let Some(entry) = self.registry.get(root) else {
            return Vec::new();
        };
        entry
            .extra
            .get("children")
            .and_then(serde_json::Value::as_array)
            .map(|children| {
                children
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn index_config_for(&self, root: &str) -> ProjectIndexConfig {
        let paths = trace_config::paths::Paths::with_home_and_user_home(
            self.config.data_dir.clone(),
            self.config.home_dir.clone(),
        );
        match trace_config::config::load_config(&paths, Some(Path::new(root))) {
            Ok(config) => {
                let mut children = config.children.clone();
                for child in self.registry_children_for(root) {
                    if !children.iter().any(|existing| existing == &child) {
                        children.push(child);
                    }
                }
                let descendant_exclude =
                    descendant_exclude_globs_for(root, &self.registry.roots(), &children);
                let filter = trace_index::PathFilter::new(
                    Path::new(root),
                    &trace_index::PathFilterConfig {
                        include: config.include.clone(),
                        exclude: config.exclude.clone(),
                        ignore_directories: config.ignore_directories.clone(),
                        ignore_patterns: config.ignore_patterns.clone(),
                        ignore_gitignore: config.ignore_gitignore,
                        children,
                        descendant_exclude: descendant_exclude.clone(),
                    },
                );
                ProjectIndexConfig {
                    ignored_dirs: merge_ignored_dirs(config.ignored_directory_names()),
                    max_file_bytes: config.security_max_file_size_bytes,
                    limits: trace_index::RepoLimits {
                        max_files: config.security_max_files,
                        max_total_bytes: config.security_max_total_bytes,
                    },
                    advisory: trace_index::RepoLimits {
                        max_files: config.advisory_max_files(),
                        max_total_bytes: config.advisory_max_total_bytes(),
                    },
                    filter: Arc::new(filter),
                    descendant_exclude_globs: descendant_exclude,
                }
            }
            Err(err) => {
                eprintln!(
                    "trace-daemon: config load failed for {root}: {err}; using security defaults"
                );
                let registry_roots = self.registry.roots();
                let registry_children = self.registry_children_for(root);
                fallback_index_config(root, &registry_roots, registry_children)
            }
        }
    }

    /// Index options configured from the merged trace config (`ignore` /
    /// `exclude`, `security.max_file_size_bytes`) plus the root limits the
    /// preflight walk enforces before any index pass starts.
    pub(crate) fn index_options_for(
        &self,
        root: &str,
        db_path: &Path,
        force: bool,
    ) -> (IndexOptions, trace_index::RepoLimits) {
        let cfg = self.index_config_for(root);
        let mut options = IndexOptions::new(root, db_path).force(force);
        for dir in cfg.ignored_dirs {
            if !options.ignored_dirs.contains(&dir) {
                options.ignored_dirs.push(dir);
            }
        }
        options.max_file_bytes = cfg.max_file_bytes;
        options.filter = Some(cfg.filter.clone());
        (options, cfg.limits)
    }

    /// Bounded preflight walk: returns the first limit breach (`max_files` /
    /// total bytes) before any DB is opened or a watcher is started. `cancel`
    /// lets a project removal abort the walk over a huge root promptly.
    pub(crate) fn preflight_limit_check(
        &self,
        root: &str,
        cancel: Option<&trace_index::CancelToken>,
    ) -> Result<trace_index::RepoLimitCheck, trace_core::TraceError> {
        let cfg = self.index_config_for(root);
        trace_index::check_repo_limits_with_filter_policy_cancel(
            Path::new(root),
            &cfg.ignored_dirs,
            cfg.max_file_bytes,
            trace_index::RepoLimitPolicy {
                limits: cfg.limits,
                advisory: cfg.advisory,
            },
            Some(cfg.filter.as_ref()),
            cancel,
        )
    }

    pub(crate) fn preflight_limit_breach(
        &self,
        root: &str,
        cancel: Option<&trace_index::CancelToken>,
    ) -> Result<Option<trace_index::LimitBreach>, trace_core::TraceError> {
        Ok(self.preflight_limit_check(root, cancel)?.breach)
    }

    /// Normalised runtime key for `root`, resolving registry aliases.
    fn effective_root(&self, root: &str) -> String {
        match self.registry.root_for(root) {
            Some(entry_root) => entry_root,
            None => normalize_abs(Path::new(root))
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// Look up a resident runtime by root or filesystem alias.
    pub(crate) fn runtime_by_root(&self, root: &str) -> Option<Arc<ProjectRuntime>> {
        let map = self.runtimes.read().unwrap_or_else(|e| e.into_inner());
        if let Some(rt) = map.get(root) {
            return Some(Arc::clone(rt));
        }
        let normalized = normalize_abs(Path::new(root));
        let normalized_str = normalized.to_string_lossy();
        if let Some(rt) = map.get(normalized_str.as_ref()) {
            return Some(Arc::clone(rt));
        }
        drop(map);
        if let Some(entry_root) = self.registry.root_for(root) {
            if entry_root != normalized_str.as_ref() {
                let map = self.runtimes.read().unwrap_or_else(|e| e.into_inner());
                if let Some(rt) = map.get(&entry_root) {
                    return Some(Arc::clone(rt));
                }
            }
        }
        let real = fs::canonicalize(&normalized).ok()?;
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
        // Fast path: deletions are rare, avoid a mutex and path normalisation
        // syscalls on every request when no deletion is active.
        if !self.deleting_active.load(Ordering::Acquire) {
            return false;
        }
        let target = normalize_abs(Path::new(root));
        let target_str = target.to_string_lossy();
        let guard = self.deleting.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return false;
        }
        if guard
            .iter()
            .any(|marked| marked == target_str.as_ref() || Path::new(marked) == target.as_path())
        {
            return true;
        }
        let Some(target_real) = fs::canonicalize(&target).ok() else {
            return false;
        };
        guard.iter().any(|marked| {
            fs::canonicalize(marked)
                .map(|marked_real| marked_real == target_real)
                .unwrap_or(false)
        })
    }

    /// Start a project deletion tombstone (cleared when the guard drops).
    pub(crate) fn begin_project_delete(self: &Arc<Self>, root: &str) -> DeletingGuard {
        let key = self.effective_root(root);
        {
            let mut guard = self.deleting.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(key.clone());
            self.deleting_active.store(true, Ordering::Release);
        }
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
        self.load_project_mode(root, false)
    }

    /// Load (or join/re-attempt) a known registered subproject served
    /// read-mostly: no `registry.json` row, DB under `index/ephemeral` so the
    /// orphan sweeps can collect it (`persist: false` in TS).
    pub(crate) fn load_read_mostly_project(self: &Arc<Self>, root: &str) -> Arc<ProjectRuntime> {
        self.load_project_mode(root, true)
    }

    fn load_project_mode(self: &Arc<Self>, root: &str, read_mostly: bool) -> Arc<ProjectRuntime> {
        let effective = if read_mostly {
            normalize_abs(Path::new(root))
                .to_string_lossy()
                .into_owned()
        } else {
            self.effective_root(root)
        };
        if self.is_project_deleting(&effective) {
            if let Some(existing) = self.runtime_by_root(&effective) {
                existing.set_status(ProjectStatus::Error("project is being removed".into()));
                return existing;
            }
            let db_path = if read_mostly {
                crate::registry::ephemeral_db_path_for(&self.config.data_dir, &effective)
            } else {
                self.db_path_for_root(&effective)
            };
            let rt = Arc::new(ProjectRuntime::with_mode(
                effective.clone(),
                db_path,
                read_mostly,
            ));
            rt.set_status(ProjectStatus::Error("project is being removed".into()));
            return rt;
        }
        let (runtime, created) = {
            let mut map = self.runtimes.write().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&effective) {
                (Arc::clone(existing), false)
            } else {
                let db_path = if read_mostly {
                    crate::registry::ephemeral_db_path_for(&self.config.data_dir, &effective)
                } else {
                    self.db_path_for_root(&effective)
                };
                let rt = Arc::new(ProjectRuntime::with_mode(
                    effective.clone(),
                    db_path,
                    read_mostly,
                ));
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
                            && (self.registry.contains(&effective) || runtime.read_mostly)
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
            || !(runtime.read_mostly || self.registry.contains(&runtime.root))
        {
            runtime.set_status(ProjectStatus::Error("project was removed".into()));
            return;
        }
        // Quarantined (oversized / heap-pressure cooldown) or dangerous roots
        // are never loaded automatically. Only an explicit add/reindex clears
        // the quarantine first; dangerous roots are never loadable.
        if let Some(reason) = self.auto_load_block_reason(&runtime.root) {
            let message = format!("Project is quarantined: {reason}");
            eprintln!("trace-daemon: refusing to load {}: {reason}", runtime.root);
            runtime.set_status(ProjectStatus::Error(message.clone()));
            self.broadcast_project_status(&runtime.root, "error", Some(&message));
            return;
        }
        // Bounded preflight: quarantine oversized roots before opening their
        // DB or starting a watcher; a root above an advisory default but under
        // the hard ceiling indexes with a warning instead.
        match self.preflight_limit_check(&runtime.root, Some(&runtime.cancel)) {
            Ok(check) => {
                if let Some(breach) = check.breach {
                    let message = breach.message();
                    eprintln!(
                        "trace-daemon: quarantining oversized project {}: {message}",
                        runtime.root
                    );
                    self.quarantine.quarantine(
                        &runtime.root,
                        crate::quarantine::QuarantineReason::Oversized,
                        &message,
                    );
                    self.stop_project_watch(&runtime.root);
                    runtime.set_warning(None);
                    let status = format!("Project quarantined: {message}");
                    runtime.set_status(ProjectStatus::Error(status.clone()));
                    self.broadcast_project_status(&runtime.root, "error", Some(&status));
                    return;
                }
                if let Some(warning) = check.warning {
                    eprintln!(
                        "trace-daemon: warning: {}: {}",
                        runtime.root,
                        warning.message()
                    );
                }
                runtime.set_warning(check.warning.map(|w| w.message()));
            }
            Err(err) => {
                let message = err.to_string();
                eprintln!(
                    "trace-daemon: project preflight failed {}: {message}",
                    runtime.root
                );
                runtime.set_status(ProjectStatus::Error(message.clone()));
                self.broadcast_project_status(&runtime.root, "error", Some(&message));
                return;
            }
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
        let baseline = self.capture_watch_baseline(&runtime.root);
        let (mut options, _limits) = self.index_options_for(&runtime.root, &runtime.db_path, false);
        options.cancel = Some(runtime.cancel.clone());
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
                self.on_project_ready(&runtime.root, baseline);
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
        // Indexing allocates parse buffers and trees; hand empty allocator
        // pages back to the OS before the next project loads.
        memory::relieve_allocator_pressure();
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
                // Background reindex/load jobs release allocator pages when
                // they finish, mirroring the inline index paths.
                memory::relieve_allocator_pressure();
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
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    pub(crate) fn session_insert(&self, session: Arc<Session>) {
        self.sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session.id.clone(), session);
    }

    fn session_remove(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
    }

    pub(crate) fn sessions_snapshot(&self) -> Vec<Arc<Session>> {
        self.sessions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Close a session: drop the server, remove its tracked client entry and
    /// broadcast `client_disconnect`.
    pub(crate) fn close_session(&self, id: &str, broadcast: bool) -> Option<Arc<Session>> {
        let session = self.session_remove(id)?;
        // Unblock a standalone GET /mcp SSE reader so it observes removal.
        session.wake_stream();
        let removed_client = self.clients_remove(&session.client_id);
        let project = removed_client
            .as_ref()
            .map(|c| c.project.clone())
            .unwrap_or_else(|| session.project_root.clone());
        if broadcast {
            self.events.broadcast(&json!({
                "type": "client_disconnect",
                "clientId": session.client_id,
                "project": project,
            }));
        }
        self.poke_activity(Some(&project));
        self.sync_sentinel_sessions(&project);
        Some(session)
    }

    /// Milliseconds until the next scheduled session sweep (0 = due now).
    fn next_sweep_timeout_ms(&self) -> i32 {
        let elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        let interval_ms = self.config.session_sweep_interval.as_millis() as u64;
        if interval_ms == 0 {
            return 0;
        }
        let last = self.sweep_last_ms.load(Ordering::Relaxed);
        let next = last.saturating_add(interval_ms);
        if elapsed_ms >= next {
            0
        } else {
            (next - elapsed_ms).min(i32::MAX as u64) as i32
        }
    }

    /// Wake fd used by SSE/accept loops to observe shutdown without polling.
    pub(crate) fn wake_fd(&self) -> Option<RawFd> {
        self.wake.fd()
    }

    fn maybe_sweep_sessions(self: &Arc<Self>) {
        let elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        let interval_ms = self.config.session_sweep_interval.as_millis() as u64;
        let last = self.sweep_last_ms.load(Ordering::Relaxed);
        if elapsed_ms.saturating_sub(last) < interval_ms {
            return;
        }
        if self
            .sweep_last_ms
            .compare_exchange(last, elapsed_ms, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let now_ms = now_ms();
        let ttl_ms = self.config.session_idle_ttl.as_millis() as u64;
        // `collectIdleSessions` in `project-bookkeeping.ts`: `idleMs <= 0`
        // disables the sweep; otherwise `now - lastSeen >= idleMs` is due.
        // A stdio proxy that was SIGKILLed or crashed never sends its DELETEs,
        // so clients whose process is gone are due regardless of the TTL.
        let dead_clients: HashSet<String> = self
            .clients_list()
            .into_iter()
            .filter(|client| {
                client
                    .pid
                    .is_some_and(|pid| !crate::session_db::process_is_alive(pid))
            })
            .map(|client| client.id)
            .collect();
        let stale: Vec<String> = self
            .sessions_snapshot()
            .into_iter()
            .filter(|session| {
                dead_clients.contains(&session.client_id)
                    || (ttl_ms > 0 && now_ms.saturating_sub(session.last_seen_ms()) >= ttl_ms)
            })
            .map(|session| session.id.clone())
            .collect();
        for session_id in stale {
            eprintln!("trace-daemon: sweeping stale MCP session {session_id}");
            self.close_session(&session_id, true);
        }
        // Idle-unload branch-index copies and garbage-collect copies whose
        // worktree is gone (mirrors TS WorktreeIndexManager timers).
        self.worktree_index.sweep_idle();
        self.worktree_index.gc();
        // Stale `/api/clients` rows (> 1 h without a PATCH touch) — matches
        // the TS serve-http sweep on the same timer.
        const CLIENT_STALE_MS: u64 = 60 * 60 * 1000;
        let cutoff = now_ms.saturating_sub(CLIENT_STALE_MS);
        let stale_clients: Vec<ClientEntry> = self
            .clients_list()
            .into_iter()
            .filter(|client| {
                dead_clients.contains(&client.id)
                    || crate::time::parse_iso8601_ms(&client.last_seen)
                        .is_some_and(|seen| seen < cutoff)
            })
            .collect();
        for client in stale_clients {
            if let Some(removed) = self.clients_remove(&client.id) {
                self.events.broadcast(&json!({
                    "type": "client_disconnect",
                    "clientId": removed.id,
                    "project": removed.project,
                }));
            }
        }
        self.maybe_sweep_session_dbs();
    }

    /// Hourly orphaned session-DB janitor (`session-db.ts` runs at startup and
    /// then once an hour). Best-effort, never waits on a live DB.
    fn maybe_sweep_session_dbs(&self) {
        const SESSION_DB_SWEEP_INTERVAL_MS: u64 = 60 * 60 * 1000;
        let now = now_ms();
        let last = self.session_db_sweep_last_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) < SESSION_DB_SWEEP_INTERVAL_MS {
            return;
        }
        if self
            .session_db_sweep_last_ms
            .compare_exchange(last, now, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let index_dir = self.config.data_dir.join("index");
        let (scanned, removed) = crate::session_db::sweep_orphaned_session_dbs(&index_dir);
        if removed > 0 {
            eprintln!(
                "trace-daemon: swept {removed} orphaned session DB(s) in {} (scanned {scanned})",
                index_dir.display()
            );
        }
    }

    // ── Resident-project runtime: activity, watchers, sentinels ──────────

    /// Number of live MCP sessions bound to `root` (the pin count that
    /// exempts a project from idle unload).
    pub(crate) fn project_ref_count(&self, root: &str) -> usize {
        let target = normalize_abs(Path::new(root));
        self.sessions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|session| {
                session.project_root == root
                    || normalize_abs(Path::new(&session.project_root)) == target
            })
            .count()
    }

    /// True while any client, MCP session, SSE subscriber or in-flight
    /// request keeps the daemon busy (idle self-exit is suppressed).
    pub(crate) fn is_busy(&self) -> bool {
        let sessions = self
            .sessions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        if sessions > 0 {
            return true;
        }
        if !self.clients_list().is_empty() {
            return true;
        }
        if self.events.subscriber_count() > 0 {
            return true;
        }
        self.active.count.load(Ordering::SeqCst) > 0
    }

    /// Record request/session/watcher activity: bumps the daemon idle clock,
    /// the per-project idle-unload clock (when `root` is given) and the idle
    /// monitor.
    pub(crate) fn poke_activity(&self, root: Option<&str>) {
        let now = now_ms();
        self.last_activity_ms.store(now, Ordering::SeqCst);
        if let Some(root) = root {
            if let Some(runtime) = self.runtime_by_root(root) {
                runtime.touch_activity();
            }
        }
        let busy = self.is_busy();
        if let Ok(mut monitor) = self.idle_monitor.lock() {
            monitor.on_activity(now, busy);
        }
    }

    /// Effective heap ceiling in MB.
    fn heap_limit_mb(&self) -> u64 {
        if self.config.heap_limit_mb == 0 {
            memory::DEFAULT_HEAP_LIMIT_MB
        } else {
            self.config.heap_limit_mb
        }
    }

    /// Build the watcher options for `root`, including descendant-root
    /// exclude globs so child projects are not double-indexed by a parent.
    fn watch_options_for(&self, root: &str) -> WatchOptions {
        let cfg = self.index_config_for(root);
        // `descendant_exclude_globs` already omits declared multi-root
        // children, mirroring `index_config_for`'s filter.
        WatchOptions {
            debounce_ms: self.config.watch_debounce_ms.max(1),
            poll_interval_ms: self.config.watch_poll_interval_ms.max(10),
            max_file_bytes: cfg.max_file_bytes,
            ignored_dirs: cfg.ignored_dirs,
            filter: Some(cfg.filter),
            descendant_exclude_globs: cfg.descendant_exclude_globs,
            ..WatchOptions::default()
        }
    }

    /// Capture the watcher's baseline snapshot before indexing starts. Edits
    /// made while the initial index runs are then seen by the watcher's first
    /// poll instead of being adopted as the already-indexed snapshot. Returns
    /// `None` when watching is disabled, the root is not a directory, or a
    /// watcher is already running (nothing to seed).
    pub(crate) fn capture_watch_baseline(&self, root: &str) -> Option<watcher::SnapshotMap> {
        if !self.config.watch_enabled
            || !Path::new(root).is_dir()
            || self
                .runtime_by_root(root)
                .map(|runtime| runtime.read_mostly)
                .unwrap_or(false)
        {
            return None;
        }
        if self
            .watchers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(root)
        {
            return None;
        }
        let opts = self.watch_options_for(root);
        watcher::snapshot_root(Path::new(root), &opts)
    }

    /// Start the polling watcher for a resident project (idempotent).
    fn start_project_watch(self: &Arc<Self>, root: &str, baseline: Option<watcher::SnapshotMap>) {
        if !self.config.watch_enabled || !Path::new(root).is_dir() {
            return;
        }
        let mut watchers = self.watchers.lock().unwrap_or_else(|e| e.into_inner());
        if watchers.contains_key(root) {
            return;
        }
        let opts = self.watch_options_for(root);

        let weak = Arc::downgrade(self);
        let root_changes = root.to_string();
        let on_changes: watcher::WatchCallback = Arc::new(move |paths| {
            if let Some(state) = weak.upgrade() {
                state.handle_watch_batch(&root_changes, &paths);
            }
        });
        let weak = Arc::downgrade(self);
        let root_deletes = root.to_string();
        let on_deletes: watcher::WatchCallback = Arc::new(move |paths| {
            if let Some(state) = weak.upgrade() {
                state.handle_watch_batch(&root_deletes, &paths);
            }
        });
        let weak = Arc::downgrade(self);
        let root_rescan = root.to_string();
        let on_rescan: watcher::RescanCallback = Arc::new(move || {
            if let Some(state) = weak.upgrade() {
                state.handle_watch_rescan(&root_rescan);
            }
        });
        if let Some(watcher) = FileWatcher::start_with_baseline(
            root.to_string(),
            opts,
            baseline,
            on_changes,
            Some(on_deletes),
            Some(on_rescan),
        ) {
            watchers.insert(root.to_string(), watcher);
        }
    }

    /// Attach resident-project services once a project reaches `ready`:
    /// start its filesystem watcher (idempotent) and heartbeat sentinel.
    /// `baseline` is the snapshot captured before this project's index run
    /// (seeds a new watcher so edits during indexing are not missed).
    pub(crate) fn on_project_ready(
        self: &Arc<Self>,
        root: &str,
        baseline: Option<watcher::SnapshotMap>,
    ) {
        // Single completion hook for inline indexing and background reindex
        // jobs: return empty allocator pages before the watcher starts.
        memory::relieve_allocator_pressure();
        let Some(runtime) = self.runtime_by_root(root) else {
            return;
        };
        // Read-mostly subprojects are indexed once, never watched (#209).
        if runtime.read_mostly {
            return;
        }
        self.start_project_watch(&runtime.root, baseline);
        self.upsert_sentinel(&runtime.root);
    }

    /// Signal and wait for one project's watcher to stop.
    pub(crate) fn stop_project_watch(&self, root: &str) {
        let watcher = self
            .watchers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(root);
        if let Some(watcher) = watcher {
            watcher.request_stop();
            watcher.wait_with_budget(Duration::from_millis(100));
        }
    }

    /// Drop all in-memory bookkeeping attached to one project root
    /// (watcher, sentinel files, throttle keys, queued reindex work) on
    /// removal. The caller holds the delete tombstone and the reindex gate.
    pub(crate) fn forget_project_runtime_state(&self, root: &str) {
        self.stop_project_watch(root);
        self.remove_sentinel(root);
        self.reindex_queues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(root);
        self.events.clear_project_throttle(root);
        idle::delete_status_sentinels_for_root(root, &self.config.data_dir);
    }

    /// Drain and stop every project watcher within a bounded total budget.
    fn stop_all_watches(&self) {
        let drained: Vec<FileWatcher> = self
            .watchers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, watcher)| watcher)
            .collect();
        for watcher in &drained {
            watcher.request_stop();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        for watcher in drained {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                drop(watcher);
                continue;
            }
            watcher.wait_with_budget(remaining.min(Duration::from_millis(500)));
        }
    }

    /// Wait for the per-project reindex PID lock with bounded backoff
    /// (250 ms doubling to 2 s). `warn_after` logs one warning when the wait
    /// exceeds that duration. Returns `None` on shutdown.
    fn acquire_reindex_lock_with_retry(
        &self,
        root: &str,
        op: &str,
        warn_after: Option<Duration>,
    ) -> Option<crate::locks::LockHandle> {
        let lock_dir = self.config.data_dir.join("locks");
        let lock_name = format!("{}-reindex", project_hash(root));
        let started = Instant::now();
        let mut delay_ms = idle::QUEUED_REINDEX_RETRY_DELAY_MS;
        let mut warned = false;
        loop {
            if self.shutting_down() {
                return None;
            }
            match acquire_lock(&lock_dir, &lock_name, op) {
                Ok(handle) => return Some(handle),
                Err(_) => {
                    if let Some(warn_after) = warn_after {
                        if !warned && started.elapsed() >= warn_after {
                            warned = true;
                            eprintln!(
                                "trace-daemon: queued reindex batch for {root} still waiting on reindex lock after {}s",
                                started.elapsed().as_secs()
                            );
                        }
                    }
                    sleep_interruptible(self, Duration::from_millis(delay_ms));
                    delay_ms = idle::next_retry_delay_ms(delay_ms);
                }
            }
        }
    }

    /// Incrementally index one watcher batch for `root` under the reindex
    /// gate and lock. Deleted paths are handled by `index_paths` (missing
    /// paths prune their prior rows).
    fn handle_watch_batch(self: &Arc<Self>, root: &str, paths: &[String]) {
        if paths.is_empty() || self.shutting_down() {
            return;
        }
        let _active = self.active.enter();
        let Some(runtime) = self.runtime_by_root(root) else {
            return;
        };
        if self.is_project_deleting(&runtime.root) {
            return;
        }
        self.poke_activity(Some(&runtime.root));
        let _gate = runtime
            .reindex_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.shutting_down()
            || !self.runtime_is_current(&runtime.root, &runtime)
            || self.is_project_deleting(&runtime.root)
            || !self.registry.contains(&runtime.root)
            || self.quarantine.contains(&runtime.root)
        {
            return;
        }
        let Some(_lock) =
            self.acquire_reindex_lock_with_retry(&runtime.root, "watch-reindex", None)
        else {
            return;
        };
        if self.shutting_down()
            || !self.runtime_is_current(&runtime.root, &runtime)
            || self.is_project_deleting(&runtime.root)
        {
            return;
        }
        let (mut options, _limits) = self.index_options_for(&runtime.root, &runtime.db_path, false);
        options.cancel = Some(runtime.cancel.clone());
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        match index_paths(&options, &refs) {
            Ok(report) => {
                self.registry
                    .update_last_indexed(&runtime.root, &iso8601_now());
                runtime.touch_activity();
                if runtime.status() != ProjectStatus::Ready {
                    runtime.set_status(ProjectStatus::Ready);
                    self.broadcast_project_status(&runtime.root, "ready", None);
                }
                if report.files_indexed > 0 || report.files_removed > 0 {
                    eprintln!(
                        "trace-daemon: watcher reindex {} ({} indexed, {} removed, {} paths)",
                        runtime.root,
                        report.files_indexed,
                        report.files_removed,
                        paths.len()
                    );
                }
            }
            Err(err) => {
                eprintln!(
                    "trace-daemon: watcher reindex failed for {}: {err}",
                    runtime.root
                );
            }
        }
        memory::relieve_allocator_pressure();
    }

    /// Full reconcile walk after a dropped-event overflow. If the root has
    /// vanished, mark the runtime errored and unload it (stays registered);
    /// otherwise re-walk hash-gated under the gate and lock.
    fn handle_watch_rescan(self: &Arc<Self>, root: &str) {
        if self.shutting_down() {
            return;
        }
        let _active = self.active.enter();
        let Some(runtime) = self.runtime_by_root(root) else {
            return;
        };
        if self.quarantine.contains(&runtime.root) {
            return;
        }
        if !Path::new(&runtime.root).exists() {
            let message = format!("Project root no longer exists: {}", runtime.root);
            runtime.set_status(ProjectStatus::Error(message.clone()));
            self.broadcast_project_status(&runtime.root, "error", Some(&message));
            let root_owned = runtime.root.clone();
            self.spawn_bg(move |bg_state| {
                let _ = bg_state.unload_project(&root_owned);
            });
            return;
        }
        let _gate = runtime
            .reindex_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.shutting_down()
            || !self.runtime_is_current(&runtime.root, &runtime)
            || self.is_project_deleting(&runtime.root)
            || !self.registry.contains(&runtime.root)
        {
            return;
        }
        let Some(_lock) =
            self.acquire_reindex_lock_with_retry(&runtime.root, "watch-reconcile", None)
        else {
            return;
        };
        match self.preflight_limit_check(&runtime.root, Some(&runtime.cancel)) {
            Ok(check) => {
                if let Some(breach) = check.breach {
                    let message = breach.message();
                    eprintln!(
                        "trace-daemon: quarantining oversized project {} on reconcile: {message}",
                        runtime.root
                    );
                    self.quarantine.quarantine(
                        &runtime.root,
                        crate::quarantine::QuarantineReason::Oversized,
                        &message,
                    );
                    self.stop_project_watch(&runtime.root);
                    runtime.set_warning(None);
                    let status = format!("Project quarantined: {message}");
                    runtime.set_status(ProjectStatus::Error(status.clone()));
                    self.broadcast_project_status(&runtime.root, "error", Some(&status));
                    return;
                }
                runtime.set_warning(check.warning.map(|w| w.message()));
            }
            Err(err) => {
                let message = err.to_string();
                runtime.set_status(ProjectStatus::Error(message.clone()));
                self.broadcast_project_status(&runtime.root, "error", Some(&message));
                return;
            }
        }
        let (mut options, _limits) = self.index_options_for(&runtime.root, &runtime.db_path, false);
        options.cancel = Some(runtime.cancel.clone());
        match index_repository(&options) {
            Ok(report) => {
                self.registry
                    .update_last_indexed(&runtime.root, &iso8601_now());
                runtime.touch_activity();
                if runtime.status() != ProjectStatus::Ready {
                    runtime.set_status(ProjectStatus::Ready);
                    self.broadcast_project_status(&runtime.root, "ready", None);
                }
                eprintln!(
                    "trace-daemon: watcher reconcile {} ({} files indexed, {} removed)",
                    runtime.root, report.files_indexed, report.files_removed
                );
            }
            Err(err) => {
                eprintln!(
                    "trace-daemon: watcher reconcile failed for {}: {err}",
                    runtime.root
                );
            }
        }
        memory::relieve_allocator_pressure();
    }

    // ── Status sentinels ─────────────────────────────────────────────────

    fn upsert_sentinel(&self, root: &str) {
        if !self.config.status_sentinels {
            return;
        }
        let active = self.project_ref_count(root);
        {
            let mut map = self.sentinels.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = map.get_mut(root) {
                entry.sentinel.set_sessions_active(active);
                return;
            }
        }
        let mut sentinel = StatusSentinel::new(root, &self.config.data_dir, iso8601_now(), "http");
        sentinel.set_sessions_active(active);
        sentinel.flush();
        self.sentinels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                root.to_string(),
                SentinelEntry {
                    sentinel,
                    last_flush_ms: now_ms(),
                },
            );
    }

    pub(crate) fn remove_sentinel(&self, root: &str) {
        if let Some(entry) = self
            .sentinels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(root)
        {
            entry.sentinel.stop();
        }
    }

    fn remove_all_sentinels(&self) {
        let drained: Vec<SentinelEntry> = self
            .sentinels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        for entry in drained {
            entry.sentinel.stop();
        }
    }

    /// Update a resident project's sentinel active-session count (retargets
    /// its flush cadence between 5 s active / 30 s idle).
    pub(crate) fn sync_sentinel_sessions(&self, root: &str) {
        let count = self.project_ref_count(root);
        let mut map = self.sentinels.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(root) {
            entry.sentinel.set_sessions_active(count);
        }
    }

    /// Record one MCP tool call result in the project's status sentinel.
    pub(crate) fn record_tool_call(&self, root: &str, success: bool) {
        let mut map = self.sentinels.lock().unwrap_or_else(|e| e.into_inner());
        let key = self
            .runtime_by_root(root)
            .map(|rt| rt.root.clone())
            .unwrap_or_else(|| root.to_string());
        if let Some(entry) = map.get_mut(&key) {
            entry.sentinel.record_tool_call(success);
        }
    }

    /// Flush sentinels whose active/idle cadence is due.
    fn flush_due_sentinels(&self, now: u64) {
        let mut map = self.sentinels.lock().unwrap_or_else(|e| e.into_inner());
        for (root, entry) in map.iter_mut() {
            let interval = entry.sentinel.flush_interval_ms();
            if now.saturating_sub(entry.last_flush_ms) >= interval {
                entry
                    .sentinel
                    .set_sessions_active(self.project_ref_count(root));
                entry.sentinel.flush();
                entry.last_flush_ms = now;
            }
        }
    }

    // ── Idle unload / eager cap / sweep ──────────────────────────────────

    /// Unload one idle project from memory: stops its watcher, drops the
    /// runtime/holder and writes `project_status: unloaded`. The registry row
    /// survives so the next request lazily reloads. Refuses busy/pinned
    /// projects and a runtime whose gate is held.
    pub(crate) fn unload_project(self: &Arc<Self>, root: &str) -> bool {
        if self.shutting_down() {
            return false;
        }
        let Some(runtime) = self.runtime_by_root(root) else {
            return false;
        };
        if matches!(
            runtime.status(),
            ProjectStatus::Starting | ProjectStatus::Indexing
        ) {
            return false;
        }
        if self.project_ref_count(&runtime.root) > 0 {
            return false;
        }
        let gate = match runtime.reindex_gate.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(poison)) => poison.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return false,
        };
        // Re-check under the gate: a request may have touched/pinned it.
        if matches!(
            runtime.status(),
            ProjectStatus::Starting | ProjectStatus::Indexing
        ) || self.project_ref_count(&runtime.root) > 0
            || self.is_project_deleting(&runtime.root)
            || !self.runtime_is_current(&runtime.root, &runtime)
        {
            return false;
        }
        // Detach the watcher without blocking yet: a callback may be waiting
        // on the gate we hold. It re-checks runtime membership after waking.
        let watcher = self
            .watchers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&runtime.root);
        // Clean up bookkeeping and announce the unload while this runtime is
        // still current under the gate, BEFORE removing it from the runtimes
        // map: a lazy request for the registered root can only create a
        // replacement runtime after the removal, so this unload can never
        // clobber the replacement's sentinel, throttle or reindex queue.
        self.remove_sentinel(&runtime.root);
        self.events.clear_project_throttle(&runtime.root);
        self.reindex_queues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&runtime.root);
        self.broadcast_project_status(&runtime.root, "unloaded", None);
        runtime.release_holder();
        let removed = self.remove_runtime_if_current(&runtime.root, &runtime);
        drop(gate);
        if let Some(watcher) = watcher {
            watcher.request_stop();
            watcher.wait_with_budget(Duration::from_millis(500));
        }
        if !removed {
            // Lost a race with another removal of this exact runtime; its
            // bookkeeping was already cleaned above and any replacement keeps
            // its own watcher (detached one stops above, never reinserted).
            return false;
        }
        // A project that idle-unloads keeps its registry row for lazy reload,
        // but cached analysis bodies/observers are pure recomputes — drop them
        // now instead of retaining multi-MB graph/coverage payloads for an
        // unloaded project until removal or process restart.
        crate::api_analysis::clear_project_analysis_caches(&runtime.root, &runtime.db_path);
        eprintln!(
            "trace-daemon: unloaded idle project {} (stays registered)",
            runtime.root
        );
        true
    }

    /// Build resident candidates for sweep planning.
    fn resident_candidates(&self) -> Vec<idle::ResidentCandidate> {
        self.runtime_snapshot()
            .into_iter()
            .map(|runtime| {
                let status = runtime.status();
                idle::ResidentCandidate {
                    root: runtime.root.clone(),
                    last_accessed_at: runtime.last_accessed_ms(),
                    busy: matches!(status, ProjectStatus::Starting | ProjectStatus::Indexing),
                    ref_count: self.project_ref_count(&runtime.root),
                }
            })
            .collect()
    }

    /// Prune registered projects whose root folder no longer exists.
    ///
    /// `debounce_ms` throttles repeated list-triggered sweeps; startup passes
    /// `0` so the first sweep always runs. Roots on unmounted volumes are
    /// preserved by `missing_root::is_prunable_missing_root`. Returns the
    /// roots removed.
    pub(crate) fn prune_missing_projects(self: &Arc<Self>, debounce_ms: u64) -> Vec<String> {
        if !self.config.prune_missing_projects {
            return Vec::new();
        }
        if debounce_ms > 0 {
            let now = now_ms();
            let last = self.last_missing_prune_ms.load(Ordering::SeqCst);
            if last != 0 && now.saturating_sub(last) < debounce_ms {
                return Vec::new();
            }
            if self
                .last_missing_prune_ms
                .compare_exchange(last, now, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Vec::new();
            }
        }
        let mut removed = Vec::new();
        for root in self.registry.roots() {
            if self.dangerous_root_reason(&root).is_some() {
                continue;
            }
            if !crate::missing_root::is_prunable_missing_root(&root) {
                continue;
            }
            if crate::api::prune_registered_project(self, &root) {
                eprintln!("trace-daemon: pruned missing project {root}");
                removed.push(root);
            }
        }
        removed
    }

    /// One idle-unload / LRU sweep tick (`unloadIdleProjects`).
    pub(crate) fn run_idle_sweep(self: &Arc<Self>) {
        let now = now_ms();
        let idle_ms = self
            .config
            .project_idle_unload_minutes
            .saturating_mul(60_000);
        let max_loaded = self.config.eager_load_projects;
        self.last_sweep_tick_ms.store(now, Ordering::SeqCst);
        // Expired analysis bodies (graph/smells/coverage/full-stats) are only
        // dropped lazily on reuse; release them on every sweep tick too.
        crate::api_analysis::purge_expired_analysis_caches(now);
        // Allocator relief runs on every sweep tick, even when no rule is armed.
        memory::relieve_allocator_pressure();
        if idle_ms == 0 && max_loaded == 0 {
            return;
        }
        let residents = self.resident_candidates();
        let plan = idle::plan_unload(&residents, now, idle_ms, max_loaded);
        *self
            .last_sweep_eligibility
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = plan.eligibility;
        for root in &plan.roots {
            self.unload_project(root);
        }
        if !plan.roots.is_empty() {
            // Release empty pages retained after the unloaded DBs closed.
            memory::relieve_allocator_pressure();
        }
        let post_loaded = self.runtime_snapshot().len();
        let still_over = max_loaded > 0 && post_loaded > max_loaded;
        let warn = self
            .over_cap_latch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(still_over);
        if warn {
            eprintln!(
                "trace-daemon: Idle-unload sweep over maxLoaded ({post_loaded} loaded > {max_loaded}) but nothing evictable — remainder is indexing or serving connected clients"
            );
        }
    }

    // ── Vitals, heap guard and idle exit ─────────────────────────────────

    /// Emit one vitals line and update stalled-indexing warning latches.
    fn run_vitals_tick(&self) {
        let now = now_ms();
        self.last_vitals_ms.store(now, Ordering::SeqCst);
        // Release expired cached response/graph bodies on the 60 s cadence so
        // a burst of graph views does not stay resident after its TTL.
        crate::api_analysis::purge_expired_analysis_caches(now);
        let runtimes = self.runtime_snapshot();
        let loaded = runtimes.len();
        let mut indexing = 0usize;
        let mut stall_entries: Vec<(String, String, Option<u64>)> =
            Vec::with_capacity(runtimes.len());
        for runtime in &runtimes {
            let status = runtime.status();
            let label = status.as_str().to_string();
            if matches!(status, ProjectStatus::Starting | ProjectStatus::Indexing) {
                indexing += 1;
            }
            stall_entries.push((runtime.root.clone(), label, runtime.indexing_started_ms()));
        }
        let stalled = idle::stalled_indexing(&stall_entries, now, idle::INDEXING_STALL_WARN_MS);
        let fresh = self
            .stall_latch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .warn_new(&stalled);
        for item in fresh {
            eprintln!(
                "trace-daemon: Project stuck indexing for {}s (threshold {}s) {} status={} (TRA-1843)",
                item.stalled_ms / 1000,
                idle::INDEXING_STALL_WARN_MS / 1000,
                item.root,
                item.status
            );
        }
        let idle_ms = self
            .config
            .project_idle_unload_minutes
            .saturating_mul(60_000);
        let max_loaded = self.config.eager_load_projects;
        let residents = self.resident_candidates();
        let sweep = idle::sweep_eligibility(&residents, now, idle_ms, max_loaded);
        *self
            .last_sweep_eligibility
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = sweep;
        let dropped = watcher::get_dropped_event_stats();
        let counts = memory::ProjectCounts {
            loaded,
            indexing,
            sweep: Some(memory::SweepBreakdown {
                busy: sweep.busy,
                pinned: sweep.pinned,
                fresh: sweep.fresh,
                evictable: sweep.evictable,
            }),
            reconcile: Some(memory::ReconcileCounts {
                drops: dropped.drops,
                reconciles: dropped.reconciles,
                suppressed: dropped.suppressed,
            }),
        };
        let vitals = memory::build_vitals(&counts, self.started_at.elapsed().as_secs());
        eprintln!(
            "trace-daemon: Daemon vitals {}",
            memory::vitals_to_json(&vitals)
        );
    }

    /// Sample memory and evaluate the heap guard; requests graceful shutdown
    /// on the restart threshold. The guard compares physical footprint (RSS
    /// is a diagnostic), relieves allocator pressure first, and requires a
    /// settled startup plus consecutive eligible ticks before restarting.
    fn run_heap_tick(self: &Arc<Self>) {
        let now = now_ms();
        self.last_heap_tick_ms.store(now, Ordering::SeqCst);
        if !self.heap_guard_enabled {
            return;
        }
        // Release retained allocator pages before measuring so lenient
        // footprint samples do not trigger on stale empty zones.
        crate::api_analysis::purge_expired_analysis_caches(now);
        memory::relieve_allocator_pressure();
        let limit_mb = self.heap_limit_mb();
        let sample = memory::read_heap_sample(limit_mb);
        let projects_indexing = self
            .runtime_snapshot()
            .iter()
            .filter(|runtime| {
                matches!(
                    runtime.status(),
                    ProjectStatus::Starting | ProjectStatus::Indexing
                )
            })
            .count();
        let context = memory::HeapGuardContext {
            projects_indexing,
            uptime_ms: self.started_at.elapsed().as_millis() as u64,
            startup_grace_ms: self.config.heap_guard_startup_grace.as_millis() as u64,
            startup_complete: self.startup_complete.load(Ordering::SeqCst),
        };
        let action = {
            let mut guard = self.heap_guard.lock().unwrap_or_else(|e| e.into_inner());
            let read = || memory::read_heap_sample(limit_mb);
            let mut collect = || false;
            guard.evaluate(sample, context, &read, &mut collect)
        };
        match action {
            HeapGuardAction::None => {}
            HeapGuardAction::GcRelieved { pressure, sample } => {
                eprintln!(
                    "trace-daemon: Heap pressure relieved after collection (footprint {} MB, rss {} MB, pressure {:?})",
                    sample.used_mb, sample.rss_mb, pressure
                );
            }
            HeapGuardAction::Warn { sample } => {
                eprintln!(
                    "trace-daemon: Heap pressure over warn threshold — footprint {} MB (rss {} MB) / {} MB (TRA-2056)",
                    sample.used_mb, sample.rss_mb, sample.limit_mb
                );
            }
            HeapGuardAction::Restart { sample } => {
                eprintln!(
                    "trace-daemon: Heap pressure over restart threshold — footprint {} MB (rss {} MB) / {} MB for {} consecutive ticks, requesting graceful restart (TRA-2056)",
                    sample.used_mb,
                    sample.rss_mb,
                    sample.limit_mb,
                    memory::HEAP_RESTART_CONSECUTIVE_TICKS
                );
                self.shutdown("heap-pressure");
            }
        }
    }

    /// Self-exit when nobody has touched the daemon for the configured idle
    /// timeout and no client/session/SSE/request keeps it busy.
    fn check_idle_exit(self: &Arc<Self>, now: u64) {
        if self.config.idle_exit_timeout.is_zero() || self.shutting_down() {
            return;
        }
        let busy = self.is_busy();
        let fired = {
            let mut monitor = self.idle_monitor.lock().unwrap_or_else(|e| e.into_inner());
            // Refresh on every tick: a busy period that never pokes activity
            // (e.g. an SSE subscriber or a straddling request) must clear any
            // armed deadline and keep the idle clock fresh, and the transition
            // back to idle must re-arm from the last activity instead of
            // firing a stale past deadline immediately.
            let last = if busy {
                self.last_activity_ms.store(now, Ordering::SeqCst);
                now
            } else {
                self.last_activity_ms.load(Ordering::SeqCst)
            };
            monitor.on_activity(last, busy);
            monitor.poll(now, busy)
        };
        if fired {
            eprintln!("trace-daemon: Daemon idle — self-exiting");
            self.shutdown("idle-exit");
        }
    }

    // ── Queued reindex-file drain ────────────────────────────────────────

    /// Enqueue one reindex-file path for background indexing. Returns true
    /// when the caller should spawn the drain worker for this root.
    pub(crate) fn enqueue_reindex_file(&self, root: &str, rel_path: String) -> bool {
        let mut map = self
            .reindex_queues
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(root.to_string()).or_insert_with(|| ReindexDrain {
            queue: ReindexQueue::new(),
            draining: false,
        });
        entry.queue.enqueue(rel_path, now_ms());
        if entry.draining {
            false
        } else {
            entry.draining = true;
            true
        }
    }

    /// Drain queued reindex-file paths for one project in batches of
    /// `QUEUED_REINDEX_MAX_BATCH`, holding the reindex gate + PID lock and
    /// retrying the lock with 250→2000 ms backoff.
    pub(crate) fn drain_reindex_queue(self: &Arc<Self>, root: String) {
        loop {
            if self.shutting_down() {
                self.finish_reindex_drain(&root, true);
                return;
            }
            let batch = {
                let mut map = self
                    .reindex_queues
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                match map.get_mut(&root) {
                    Some(entry) => entry.queue.take_batch(idle::QUEUED_REINDEX_MAX_BATCH),
                    None => Vec::new(),
                }
            };
            if batch.is_empty() {
                let mut map = self
                    .reindex_queues
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let still_pending = map
                    .get(&root)
                    .map(|entry| !entry.queue.is_empty())
                    .unwrap_or(false);
                if still_pending {
                    continue;
                }
                map.remove(&root);
                return;
            }
            let Some(runtime) = self.runtime_by_root(&root) else {
                continue;
            };
            if self.is_project_deleting(&runtime.root)
                || !(self.registry.contains(&runtime.root) || runtime.read_mostly)
            {
                continue;
            }
            if self.quarantine.contains(&runtime.root) {
                self.finish_reindex_drain(&root, true);
                return;
            }
            // Acquire the reindex gate, polling so shutdown/project removal
            // are observed while waiting behind a load or full reindex.
            let gate = loop {
                if self.shutting_down() {
                    break None;
                }
                match runtime.reindex_gate.try_lock() {
                    Ok(guard) => break Some(guard),
                    Err(std::sync::TryLockError::Poisoned(poison)) => {
                        break Some(poison.into_inner())
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        if !self.runtime_is_current(&runtime.root, &runtime)
                            || self.is_project_deleting(&runtime.root)
                        {
                            break None;
                        }
                        sleep_interruptible(self, Duration::from_millis(10));
                    }
                }
            };
            let Some(_gate) = gate else {
                continue;
            };
            if self.shutting_down()
                || self.is_project_deleting(&runtime.root)
                || !self.runtime_is_current(&runtime.root, &runtime)
                || !(self.registry.contains(&runtime.root) || runtime.read_mostly)
            {
                continue;
            }
            let Some(_lock) = self.acquire_reindex_lock_with_retry(
                &runtime.root,
                "reindex-file-http",
                Some(Duration::from_millis(idle::QUEUED_REINDEX_WAIT_WARN_MS)),
            ) else {
                self.finish_reindex_drain(&root, true);
                return;
            };
            if self.shutting_down()
                || self.is_project_deleting(&runtime.root)
                || !self.runtime_is_current(&runtime.root, &runtime)
            {
                continue;
            }
            let refs: Vec<&str> = batch.iter().map(|(path, _)| path.as_str()).collect();
            let (mut options, _limits) =
                self.index_options_for(&runtime.root, &runtime.db_path, false);
            options.cancel = Some(runtime.cancel.clone());
            let started = Instant::now();
            match index_paths(&options, &refs) {
                Ok(report) => {
                    crate::api_core::record_reindex(
                        self,
                        "http",
                        report.files_indexed as i64,
                        started.elapsed().as_secs_f64() * 1000.0,
                        None,
                        false,
                    );
                    self.registry
                        .update_last_indexed(&runtime.root, &iso8601_now());
                    runtime.touch_activity();
                    if runtime.status() != ProjectStatus::Ready {
                        runtime.set_status(ProjectStatus::Ready);
                        self.broadcast_project_status(&runtime.root, "ready", None);
                    }
                }
                Err(err) => {
                    crate::api_core::record_reindex(
                        self,
                        "http",
                        0,
                        started.elapsed().as_secs_f64() * 1000.0,
                        None,
                        true,
                    );
                    eprintln!(
                        "trace-daemon: queued reindex-file failed for {} ({} paths): {err}",
                        runtime.root,
                        batch.len()
                    );
                }
            }
            memory::relieve_allocator_pressure();
        }
    }

    fn finish_reindex_drain(&self, root: &str, clear: bool) {
        let mut map = self
            .reindex_queues
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if clear {
            map.remove(root);
        } else if let Some(entry) = map.get_mut(root) {
            entry.draining = false;
            if entry.queue.is_empty() {
                map.remove(root);
            }
        }
    }

    /// Build the `/debug/memory` payload.
    pub(crate) fn debug_memory_report(&self) -> memory::MemoryReport {
        let runtimes = self.runtime_snapshot();
        let loaded_projects: Vec<memory::LoadedProjectInfo> = runtimes
            .iter()
            .map(|runtime| memory::LoadedProjectInfo {
                root: runtime.root.clone(),
                status: runtime.status().as_str().to_string(),
            })
            .collect();
        let sessions = self.sessions_snapshot();
        let distinct_roots: HashSet<String> = sessions
            .iter()
            .map(|session| session.project_root.clone())
            .collect();
        let stall_warned_roots = self
            .stall_latch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        let deps = memory::MemoryReportDeps {
            clients: self.clients_list().len(),
            sse_connections: self.events.subscriber_count(),
            rate_buckets: self.rate.len(),
            last_progress_emitted_at: self.events.throttle_len(),
            progress_unsubscribers: 0,
            project_sessions: distinct_roots.len(),
            session_transports: sessions.len(),
            session_handles: sessions.len(),
            session_clients: sessions.len(),
            session_last_seen: sessions.len(),
            registered_projects: self.registry.roots().len(),
            recent_reindex_total_entries: 0,
            recent_reindex_projects: 0,
            project_stats_cache_entries: 0,
            tree_cache_entries: 0,
            tree_cache_approx_bytes: 0,
            descendant_wake_entries: 0,
            stall_warned_roots,
            resource_pool_entries: distinct_roots.len(),
            session_journal_entries: 0,
            session_journal_compact_bytes: 0,
            session_journals: Vec::new(),
            loaded_projects,
        };
        let limit_mb = self.heap_limit_mb();
        let limit_bytes = limit_mb.saturating_mul(1024 * 1024);
        let sample = memory::read_memory_process(limit_mb);
        let uptime = self.started_at.elapsed().as_secs_f64();
        memory::build_memory_report_at(&deps, &sample, limit_bytes, uptime)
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
        // Match TS `ensureGlobalDirs()` on daemon/server boot: create the
        // state/index dirs and seed the global `.config.json` template before
        // any request can read it.
        let state_paths = trace_config::paths::Paths::with_home_and_user_home(
            config.data_dir.clone(),
            config.home_dir.clone(),
        );
        trace_config::paths::ensure_global_dirs(&state_paths)?;
        let daemon_token = trace_config::paths::ensure_daemon_token(&state_paths)?;
        let listener = bind_listener(&config.host, config.port)?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;
        if !is_loopback_host(&config.host) {
            eprintln!(
                "trace-daemon: warning: bound to non-loopback host {} with --allow-remote. \
                 Loopback Host/Origin checks are disabled for this bind; only state-changing \
                 /api routes require the app token, and /mcp is unauthenticated. Put your own \
                 authentication in front.",
                config.host
            );
        }
        let registry = RegistryStore::load_with_policy(&config.data_dir, config.allow_test_roots);
        let daemon_pid = match write_daemon_pid_file(&config.data_dir) {
            Ok(guard) => Some(guard),
            Err(err) => {
                eprintln!("trace-daemon: warning: could not write daemon.pid: {err}");
                None
            }
        };
        let state = Arc::new(State::new(
            config,
            registry,
            local_addr,
            daemon_pid,
            daemon_token,
        ));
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
        // Maintenance thread (idle sweep, vitals, heap guard, sentinels, idle exit).
        {
            let maint_state = Arc::clone(&state);
            let handle = thread::Builder::new()
                .name("trace-daemon-maintenance".into())
                .spawn(move || maintenance_loop(maint_state))
                .map_err(DaemonError::Io)?;
            *state
                .maintenance_thread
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
    /// return the reason label. Blocks on the wake pipe instead of polling.
    pub fn wait_for_shutdown(&self) -> &'static str {
        crate::signals::install_signal_handlers();
        let wake_fd = self.state.wake.fd();
        let signal_fd = crate::signals::signal_wake_fd();
        loop {
            if self.state.shutting_down() {
                return "shutdown";
            }
            if let Some(name) = crate::signals::take_shutdown_signal() {
                return name;
            }
            wait_for_wake(wake_fd, signal_fd);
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
        // Heap-pressure restart: remember which roots were resident/indexing so
        // the next startup does not eagerly reload the same memory offenders
        // and loop. A normal shutdown resets those cooldowns instead.
        if reason == "heap-pressure" {
            let roots: Vec<String> = self
                .runtime_snapshot()
                .into_iter()
                .filter(|runtime| {
                    matches!(
                        runtime.status(),
                        ProjectStatus::Starting | ProjectStatus::Indexing | ProjectStatus::Ready
                    )
                })
                .map(|runtime| runtime.root.clone())
                .collect();
            if !roots.is_empty() {
                eprintln!(
                    "trace-daemon: quarantining {} resident project(s) for the next startup after heap-pressure restart",
                    roots.len()
                );
                for root in &roots {
                    self.quarantine.quarantine(
                        root,
                        crate::quarantine::QuarantineReason::HeapPressure,
                        "resident at heap-pressure restart; excluded from eager load until explicit reindex/add or a normal restart",
                    );
                }
            }
        } else {
            let cleared = self
                .quarantine
                .clear_reason(crate::quarantine::QuarantineReason::HeapPressure);
            if cleared > 0 {
                eprintln!(
                    "trace-daemon: reset {cleared} heap-pressure quarantine cooldown(s) on normal shutdown ({reason})"
                );
            }
        }
        // Stop resident-project watchers before anything else: callbacks must
        // not start new reindex work once shutdown begin.
        self.stop_all_watches();
        self.idle_monitor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop();
        // Detach the maintenance loop handle (never join: shutdown may be
        // invoked from the maintenance thread itself on idle-exit/heap-pressure).
        self.maintenance_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        // Wake the accept loop / shutdown waiters and retire idle workers.
        self.wake.wake();
        {
            let _guard = self
                .conn_pool
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.conn_pool.cv.notify_all();
        }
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
        self.worktree_index.shutdown();
        // Release DB holders and drop resident runtimes.
        self.remove_all_sentinels();
        self.reindex_queues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let runtimes: Vec<Arc<ProjectRuntime>> = {
            let mut map = self.runtimes.write().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, runtime)| runtime).collect()
        };
        for runtime in runtimes {
            runtime.release_holder();
        }
        self.sessions
            .write()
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

/// Generate and persist the per-project `.config.json` section
/// (`projects[<root>]`) the way TS `setupProject()` does before registration.
pub(crate) fn save_project_config_for_root(data_dir: &Path, root: &str) -> Result<(), String> {
    let paths = trace_config::paths::Paths::with_home(data_dir.to_path_buf());
    let section = trace_config::project_config::project_config_section(Path::new(root));
    trace_config::config::save_project_config(&paths, root, &section)
}

/// Remove the per-project `.config.json` section (`projects[<root>]`).
///
/// Mirrors TS `removeProjectConfig()`: an explicit removal must delete the
/// config section as well as the registry row, or the persisted model keeps a
/// stale entry that re-seeds it after a restart.
pub(crate) fn remove_project_config_for_root(data_dir: &Path, root: &str) -> Result<bool, String> {
    let paths = trace_config::paths::Paths::with_home(data_dir.to_path_buf());
    trace_config::config::remove_project_config(&paths, root)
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

/// Remove stale `.config.json` `projects[<root>]` sections whose key is a
/// dangerous root (OS temp tree, home, state ancestor). Mirrors TS
/// `pruneProjectConfigSections()`'s dangerous-root rule so a live daemon does
/// not keep stale sections for temp probe roots in the persisted model.
fn prune_dangerous_project_config_sections(state: &State) -> usize {
    let paths = trace_config::paths::Paths::with_home(state.config.data_dir.clone());
    let raw = trace_config::config::load_global_config_raw(&paths);
    let Some(projects) = raw.get("projects").and_then(Value::as_object) else {
        return 0;
    };
    let mut removed = 0usize;
    for root in projects.keys() {
        if crate::registry::is_dangerous_root_for(
            root,
            &state.config.data_dir,
            state.config.allow_test_roots,
        )
        .is_none()
        {
            continue;
        }
        match trace_config::config::remove_project_config(&paths, root) {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(err) => {
                eprintln!(
                    "trace-daemon: failed to prune dangerous project config section {root}: {err}"
                );
            }
        }
    }
    removed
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
    let pruned_sections = prune_dangerous_project_config_sections(&state);
    if pruned_sections > 0 {
        eprintln!(
            "trace-daemon: pruned {pruned_sections} dangerous project config section(s) from .config.json"
        );
    }
    // Janitor: reclaim session DBs leaked by SIGKILLed stdio sessions
    // (TRA-2993 / `src/daemon/router/session-db.ts`). Best-effort, runs in the
    // background bootstrap thread so it never delays first requests.
    let index_dir = state.config.data_dir.join("index");
    let (scanned, removed) = crate::session_db::sweep_orphaned_session_dbs(&index_dir);
    if removed > 0 {
        eprintln!(
            "trace-daemon: swept {removed} orphaned session DB(s) in {} (scanned {scanned})",
            index_dir.display()
        );
    }
    // Auto-register cwd when it is a real project root (CLI default, matching TS).
    if state.config.add_cwd_project {
        if let Ok(cwd) = std::env::current_dir() {
            let abs = normalize_abs(&cwd);
            let abs_str = abs.to_string_lossy().into_owned();
            if abs.is_dir()
                && state.dangerous_root_reason(&abs_str).is_none()
                && !state.quarantine.contains(&abs_str)
                && state.registry.resolve_ancestor_root(&abs_str).is_none()
                && has_root_markers(&abs)
                && !state.registry.contains(&abs_str)
            {
                let db = state.default_db_path(&abs_str);
                match save_project_config_for_root(&state.config.data_dir, &abs_str) {
                    Ok(()) => match state
                        .registry
                        .register(&abs_str, db.to_string_lossy().as_ref())
                    {
                        Ok(_) => eprintln!("trace-daemon: auto-registered cwd project {abs_str}"),
                        Err(err) => {
                            eprintln!("trace-daemon: auto-register cwd failed for {abs_str}: {err}")
                        }
                    },
                    Err(err) => {
                        eprintln!(
                            "trace-daemon: auto-register cwd config failed for {abs_str}: {err}"
                        )
                    }
                }
            }
        }
    }
    // Missing-root auto-prune: registry rows whose folder was deleted
    // (including multi-level missing worktree containers) are removed before
    // eager-load selection, so a dead project is never handed to a runtime.
    // Roots on unmounted volumes are preserved by the shared policy.
    let pruned_missing = state.prune_missing_projects(0);
    if !pruned_missing.is_empty() {
        eprintln!(
            "trace-daemon: pruned {} project(s) whose folders no longer exist",
            pruned_missing.len()
        );
    }
    // Sweep orphan status sentinels left behind by removed projects (gated:
    // only past the TTL and only hashes no registry row / DB references).
    let entries = state.registry.list();
    if state.config.status_sentinels {
        let sweep = idle::sweep_orphan_status_sentinels(
            &state.config.data_dir,
            &entries,
            now_ms(),
            idle::DEFAULT_ORPHAN_STATUS_TTL_DAYS,
        );
        if !sweep.removed.is_empty() {
            eprintln!(
                "trace-daemon: swept {} orphan status sentinel(s) ({} within TTL, {} live)",
                sweep.removed.len(),
                sweep.retained_within_ttl,
                sweep.retained_live
            );
        }
    }
    // Eager-load only the most-recently-used eligible projects up to the cap;
    // the rest stay registered (`/health` reports `unloaded`) and load on
    // first request. Dangerous roots and quarantined roots (oversized or
    // heap-pressure cooldown) are never auto-selected, and they do not consume
    // the eager cap.
    let mut eligible = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(reason) = state.auto_load_block_reason(&entry.root) {
            eprintln!(
                "trace-daemon: skipping automatic load of {} ({reason})",
                entry.root
            );
        } else {
            eligible.push(entry);
        }
    }
    let selection = idle::select_eager_load_roots(&eligible, state.config.eager_load_projects);
    if !selection.deferred.is_empty() {
        eprintln!(
            "trace-daemon: deferring {} project(s) beyond eager-load cap {} (lazy load on first request)",
            selection.deferred.len(),
            state.config.eager_load_projects
        );
    }
    for entry in selection.eager {
        if state.shutting_down() {
            break;
        }
        let _ = state.load_project(&entry.root);
    }
    memory::relieve_allocator_pressure();
    state.startup_complete.store(true, Ordering::SeqCst);
}

/// Remaining milliseconds until `last + interval_ms`, or `None` when the
/// timer is disabled (`interval_ms == 0`).
fn timer_due_in_ms(now: u64, last: u64, interval_ms: u64) -> Option<u64> {
    (interval_ms > 0).then(|| last.saturating_add(interval_ms).saturating_sub(now))
}

/// Compute one coalesced maintenance wait: the earliest of the configured
/// periodic timers (idle sweep, vitals, heap guard, sentinel flush, orphan
/// sentinel sweep), the armed idle-exit deadline, and the `max_wait` wake cap.
/// This replaces the old fixed 250 ms/10 ms polling loop so idle daemons wake
/// only when a timer is actually due (and at `maintenance_tick`, 1 s default).
fn next_maintenance_wait(state: &State, max_wait: Duration) -> Duration {
    let now = now_ms();
    let mut wait_ms = max_wait.as_millis().min(i32::MAX as u128) as u64;
    let consider = |wait_ms: &mut u64, due: Option<u64>| {
        if let Some(ms) = due {
            *wait_ms = (*wait_ms).min(ms);
        }
    };
    consider(
        &mut wait_ms,
        timer_due_in_ms(
            now,
            state.last_sweep_tick_ms.load(Ordering::SeqCst),
            state.config.idle_sweep_interval.as_millis() as u64,
        ),
    );
    consider(
        &mut wait_ms,
        timer_due_in_ms(
            now,
            state.last_vitals_ms.load(Ordering::SeqCst),
            state.config.vitals_interval.as_millis() as u64,
        ),
    );
    if state.heap_guard_enabled {
        consider(
            &mut wait_ms,
            timer_due_in_ms(
                now,
                state.last_heap_tick_ms.load(Ordering::SeqCst),
                state.config.heap_guard_interval.as_millis() as u64,
            ),
        );
    }
    if state.config.status_sentinels {
        const ORPHAN_MS: u64 = idle::DEFAULT_ORPHAN_STATUS_TTL_DAYS * 24 * 60 * 60 * 1000;
        consider(
            &mut wait_ms,
            timer_due_in_ms(
                now,
                state.last_orphan_sweep_ms.load(Ordering::SeqCst),
                ORPHAN_MS,
            ),
        );
        {
            let map = state.sentinels.lock().unwrap_or_else(|e| e.into_inner());
            for entry in map.values() {
                let interval = entry.sentinel.flush_interval_ms();
                let due = entry
                    .last_flush_ms
                    .saturating_add(interval)
                    .saturating_sub(now);
                wait_ms = wait_ms.min(due);
            }
        }
    }
    if !state.config.idle_exit_timeout.is_zero() {
        let monitor = state.idle_monitor.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(deadline) = monitor.deadline_ms() {
            wait_ms = wait_ms.min(deadline.saturating_sub(now));
        }
    }
    Duration::from_millis(wait_ms.clamp(1, i32::MAX as u64))
}

/// Block the maintenance loop for `timeout` or until shutdown wakes the pipe.
/// Returns true when the wake pipe is readable (caller drains it).
#[cfg(unix)]
fn wait_for_maintenance_wake(state: &State, timeout: Duration) -> bool {
    let Some(fd) = state.wake.fd() else {
        thread::sleep(timeout);
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let remaining = deadline.saturating_duration_since(now);
        let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc > 0 {
            return (pfd.revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP)) != 0;
        }
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
            return false;
        }
    }
}

#[cfg(not(unix))]
fn wait_for_maintenance_wake(_state: &State, timeout: Duration) -> bool {
    thread::sleep(timeout);
    false
}

/// Background maintenance loop: idle-unload sweep, vitals, heap guard,
/// sentinel flushes and idle self-exit.
fn maintenance_loop(state: Arc<State>) {
    let tick = state.config.maintenance_tick.max(Duration::from_millis(10));
    while !state.shutting_down() {
        let now = now_ms();
        let sweep_ms = state.config.idle_sweep_interval.as_millis() as u64;
        if sweep_ms > 0
            && now.saturating_sub(state.last_sweep_tick_ms.load(Ordering::SeqCst)) >= sweep_ms
        {
            state.run_idle_sweep();
        }
        let vitals_ms = state.config.vitals_interval.as_millis() as u64;
        if vitals_ms > 0
            && now.saturating_sub(state.last_vitals_ms.load(Ordering::SeqCst)) >= vitals_ms
        {
            state.run_vitals_tick();
        }
        let heap_ms = state.config.heap_guard_interval.as_millis() as u64;
        if heap_ms > 0
            && now.saturating_sub(state.last_heap_tick_ms.load(Ordering::SeqCst)) >= heap_ms
        {
            state.run_heap_tick();
        }
        if state.config.status_sentinels {
            state.flush_due_sentinels(now);
        }
        let orphan_ms = idle::DEFAULT_ORPHAN_STATUS_TTL_DAYS * 24 * 60 * 60 * 1000;
        if state.config.status_sentinels
            && now.saturating_sub(state.last_orphan_sweep_ms.load(Ordering::SeqCst)) >= orphan_ms
        {
            state.last_orphan_sweep_ms.store(now, Ordering::SeqCst);
            let entries = state.registry.list();
            let sweep = idle::sweep_orphan_status_sentinels(
                &state.config.data_dir,
                &entries,
                now,
                idle::DEFAULT_ORPHAN_STATUS_TTL_DAYS,
            );
            if !sweep.removed.is_empty() {
                eprintln!(
                    "trace-daemon: swept {} orphan status sentinel(s)",
                    sweep.removed.len()
                );
            }
        }
        state.check_idle_exit(now);
        // Sleep once until the next timer is due (or the wake cap), waking
        // immediately on shutdown via the shared wake pipe.
        let wait = next_maintenance_wait(&state, tick);
        if wait_for_maintenance_wake(&state, wait) && !state.shutting_down() {
            // The wake pipe is shared with the accept loop, SSE readers and
            // shutdown waiters: never drain the shutdown byte out from under
            // them. A stray non-shutdown wake is drained so poll cannot spin.
            state.wake.drain();
        }
    }
}

/// Wait for the listener or the shutdown wake fd. Returns true when a new
/// connection is pending; false on timeout, wake-fd readiness or error.
#[cfg(unix)]
fn wait_readable_or_wake(listener: &TcpListener, wake_fd: Option<RawFd>, timeout_ms: i32) -> bool {
    use std::os::unix::io::AsRawFd;
    let mut fds = [
        libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        if rc == 0 {
            return false;
        }
        return (fds[0].revents & libc::POLLIN) != 0;
    }
}

#[cfg(not(unix))]
fn wait_readable_or_wake(
    _listener: &TcpListener,
    _wake_fd: Option<RawFd>,
    timeout_ms: i32,
) -> bool {
    thread::sleep(Duration::from_millis(timeout_ms.clamp(0, 50) as u64));
    true
}

#[cfg(unix)]
fn wait_for_wake(wake_fd: Option<RawFd>, signal_fd: Option<RawFd>) {
    if wake_fd.is_none() && signal_fd.is_none() {
        thread::sleep(Duration::from_millis(20));
        return;
    }
    let mut fds = [
        libc::pollfd {
            fd: wake_fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: signal_fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            thread::sleep(Duration::from_millis(20));
            return;
        }
        return;
    }
}

#[cfg(not(unix))]
fn wait_for_wake(_wake_fd: Option<RawFd>, _signal_fd: Option<RawFd>) {
    thread::sleep(Duration::from_millis(20));
}

fn accept_loop(state: Arc<State>, listener: TcpListener) {
    let wake_fd = state.wake_fd();
    loop {
        if state.shutting_down() {
            break;
        }
        let timeout_ms = state.next_sweep_timeout_ms();
        if timeout_ms == 0 {
            state.maybe_sweep_sessions();
            continue;
        }
        let ready = wait_readable_or_wake(&listener, wake_fd, timeout_ms);
        if state.shutting_down() {
            break;
        }
        if !ready {
            state.maybe_sweep_sessions();
            continue;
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
                dispatch_connection(&state, stream, peer);
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                #[cfg(unix)]
                thread::sleep(Duration::from_millis(1));
                #[cfg(not(unix))]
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

fn dispatch_connection(state: &Arc<State>, stream: TcpStream, peer: SocketAddr) {
    let guard = state.active.enter();
    let job = ConnJob {
        stream,
        peer,
        _guard: guard,
    };
    let mut pool = state
        .conn_pool
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Only reserve an idle worker that is not already matched to a queued
    // job. A notified worker keeps `idle` counted until it wakes and takes its
    // job, so checking `idle > 0` alone would queue several jobs behind one
    // worker and strand them when it enters a long-lived SSE handler.
    if pool.idle > pool.queue.len() {
        pool.queue.push_back(job);
        state.conn_pool.cv.notify_one();
        return;
    }
    // No unreserved warm worker: spawn before queuing so a spawn failure drops
    // the job and its active guard cleanly.
    pool.workers += 1;
    let worker_state = Arc::clone(state);
    let spawned = thread::Builder::new()
        .name("trace-daemon-conn".into())
        .spawn(move || connection_worker(worker_state));
    match spawned {
        Ok(_) => {
            pool.queue.push_back(job);
            state.conn_pool.cv.notify_one();
        }
        Err(err) => {
            pool.workers = pool.workers.saturating_sub(1);
            drop(pool);
            eprintln!("trace-daemon: failed to spawn connection worker: {err}");
        }
    }
}

fn connection_worker(state: Arc<State>) {
    loop {
        let job = {
            let mut pool = state
                .conn_pool
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = pool.queue.pop_front() {
                    break Some(job);
                }
                if state.shutting_down() || pool.idle >= MAX_IDLE_CONN_WORKERS {
                    break None;
                }
                pool.idle += 1;
                let (guard, timeout) = state
                    .conn_pool
                    .cv
                    .wait_timeout(pool, CONN_IDLE_KEEPALIVE)
                    .unwrap_or_else(|e| e.into_inner());
                pool = guard;
                pool.idle = pool.idle.saturating_sub(1);
                if pool.queue.is_empty() && timeout.timed_out() {
                    break None;
                }
            }
        };
        let Some(job) = job else {
            let mut pool = state
                .conn_pool
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pool.workers = pool.workers.saturating_sub(1);
            return;
        };
        let ConnJob {
            stream,
            peer,
            _guard: guard,
        } = job;
        handle_connection(&state, stream, peer);
        drop(guard);
    }
}

fn handle_connection(state: &Arc<State>, stream: TcpStream, peer: SocketAddr) {
    http::set_response_origin(None);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nodelay(true);
    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let mut reader = http::StackBufReader::new(&stream);
    let request = {
        let mut on_continue = || {
            let _ = writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            let _ = writer.flush();
        };
        http::read_request_with_continue(&mut reader, &mut on_continue)
    };
    let request = match request {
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
    // Mirror the TS listener: an app-origin request carries the app CORS
    // headers even on a refusal, so the desktop UI can read the error body.
    if request.header("origin") == Some(boundary::APP_RENDERER_ORIGIN) {
        http::set_response_origin(Some(boundary::APP_RENDERER_ORIGIN));
    }
    // Enforce Host/Origin and the per-install token before any route runs,
    // including OPTIONS preflight and /mcp.
    let allow = match boundary::evaluate(&request, state.config.allow_remote, &state.daemon_token) {
        Ok(allow) => allow,
        Err((status, error)) => {
            let resp = HttpResponse::json(status, &json!({"error": error}));
            let _ = http::write_response(&mut writer, &resp);
            return;
        }
    };
    if state.shutting_down() {
        let resp = HttpResponse::json(503, &json!({"error": "Daemon is shutting down"}));
        let _ = http::write_response(&mut writer, &resp);
        return;
    }
    if request.method == "OPTIONS" {
        let resp = boundary::preflight_response(&request, allow.app_origin);
        let _ = http::write_response(&mut writer, &resp);
        return;
    }
    if !state.rate.allow_ip(peer.ip(), now_ms()) {
        let mut resp = HttpResponse::json(429, &json!({"error": "Too many requests"}));
        resp.set_header("Retry-After", "60");
        let _ = http::write_response(&mut writer, &resp);
        return;
    }
    route(state, request, &mut writer);
    http::set_response_origin(None);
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
    fn session_notifier_caps_pending_queue_keeping_newest() {
        let notifier = SessionNotifier::new();
        for i in 0..(SESSION_NOTIFIER_MAX_PENDING + 10) {
            notifier.push(json!(i));
        }
        let taken = notifier.take();
        assert_eq!(taken.len(), SESSION_NOTIFIER_MAX_PENDING);
        assert_eq!(taken.first(), Some(&json!(10)));
        assert_eq!(taken.last(), Some(&json!(SESSION_NOTIFIER_MAX_PENDING + 9)));
    }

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
    fn descendant_exclude_globs_skip_declared_children_but_keep_nested_roots() {
        let roots = vec![
            "/repo".to_string(),
            "/repo/packages/a".to_string(),
            "/repo/packages/a/sub".to_string(),
            "/repo/other".to_string(),
        ];
        let children = vec!["packages/a".to_string()];
        assert_eq!(
            descendant_exclude_globs_for("/repo", &roots, &children),
            vec!["packages/a/sub/**".to_string(), "other/**".to_string()]
        );
    }

    #[test]
    fn fallback_index_config_keeps_registry_descendant_exclusions() {
        let tmp = trace_testkit::TempDir::new("daemon-fallback-filter");
        let root = tmp.path();
        let root_str = root.to_string_lossy().into_owned();
        let child_a = root.join("packages/a");
        let child_sub = root.join("packages/a/sub");
        let other = root.join("other");
        let registry_roots = vec![
            root_str.clone(),
            child_a.to_string_lossy().into_owned(),
            child_sub.to_string_lossy().into_owned(),
            other.to_string_lossy().into_owned(),
        ];
        let registry_children = vec![child_a.to_string_lossy().into_owned()];
        let cfg = fallback_index_config(&root_str, &registry_roots, registry_children);
        assert_eq!(
            cfg.descendant_exclude_globs,
            vec!["packages/a/sub/**".to_string(), "other/**".to_string()]
        );
        assert!(cfg.filter.allows_file("packages/a/src/keep.ts"));
        assert!(!cfg.filter.allows_file("packages/a/sub/owned.ts"));
        assert!(!cfg.filter.allows_file("other/lib.ts"));
        assert_eq!(cfg.limits.max_files, trace_config::config::HARD_MAX_FILES);
        assert_eq!(
            cfg.limits.max_total_bytes,
            trace_config::config::HARD_MAX_TOTAL_BYTES
        );
        assert_eq!(
            cfg.advisory.max_files,
            trace_config::config::DEFAULT_MAX_FILES
        );
        assert_eq!(
            cfg.advisory.max_total_bytes,
            trace_config::config::DEFAULT_MAX_TOTAL_BYTES
        );
    }

    #[test]
    fn active_counter_drains_and_times_out() {
        let counter = Arc::new(ActiveCounter::new());
        let guard = counter.enter();
        assert!(!counter.wait_zero(Duration::from_millis(10)));
        drop(guard);
        assert!(counter.wait_zero(Duration::from_millis(10)));
    }

    #[test]
    fn rate_limiter_ip_entry_matches_string_rules() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        let limiter = RateLimiter::with_limits(1_000, 1, 10);
        let loopback_v4 = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        let loopback_v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let mapped = IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 1));
        for ip in [loopback_v4, loopback_v6, mapped] {
            for _ in 0..5 {
                assert!(limiter.allow_ip(ip, 100));
            }
        }
        let remote = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5));
        assert!(limiter.allow_ip(remote, 100));
        assert!(!limiter.allow_ip(remote, 101));
        assert!(limiter.allow_ip(remote, 1_100));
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
        assert_eq!(
            cfg.eager_load_projects,
            crate::config::DEFAULT_EAGER_LOAD_PROJECTS
        );
        assert_eq!(cfg.eager_load_projects, 4);
        assert_eq!(cfg.project_idle_unload_minutes, 30);
        assert_eq!(
            cfg.heap_guard_startup_grace,
            Duration::from_millis(memory::DEFAULT_HEAP_STARTUP_GRACE_MS)
        );
    }

    #[test]
    fn config_session_idle_ttl_follows_global_config() {
        let tmp = trace_testkit::TempDir::new("daemon-idle-config");
        let default_cfg = DaemonConfig::new(tmp.path());
        assert_eq!(default_cfg.session_idle_ttl, Duration::from_secs(15 * 60));
        fs::write(
            tmp.path().join(".config.json"),
            r#"{"project_idle_unload_minutes": 20}"#,
        )
        .unwrap();
        let cfg = DaemonConfig::new(tmp.path());
        assert_eq!(cfg.session_idle_ttl, Duration::from_secs(10 * 60));
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_wake_pipe_becomes_readable() {
        use std::os::unix::io::AsRawFd;
        let wake = ShutdownWake::new();
        let fd = wake.fd().expect("unix wake fd");
        wake.wake();
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 100) };
        assert!(rc > 0 && (pfd.revents & libc::POLLIN) != 0);
        let mut byte = [0u8; 1];
        let n = unsafe {
            libc::read(
                wake.read.as_raw_fd(),
                byte.as_mut_ptr() as *mut libc::c_void,
                1,
            )
        };
        assert_eq!(n, 1);
    }

    #[test]
    fn burst_sse_connections_are_not_stranded_with_idle_workers() {
        use std::io::{Read, Write};
        use std::sync::Barrier;

        let tmp = trace_testkit::TempDir::new("daemon-burst-sse");
        let mut config = DaemonConfig::new(tmp.path().join("data"));
        config.port = 0;
        config.add_cwd_project = false;
        config.sse_ping_interval = Duration::from_millis(20);
        let daemon = Daemon::start(config).expect("start daemon");
        let addr = daemon.local_addr();

        // Warm one worker, then wait until it is back in the idle pool.
        let mut warm = TcpStream::connect(addr).expect("connect warmup");
        warm.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        warm.write_all(
            format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .unwrap();
        warm.flush().unwrap();
        let mut warm_raw = Vec::new();
        warm.read_to_end(&mut warm_raw).expect("read warmup");
        assert!(String::from_utf8_lossy(&warm_raw).starts_with("HTTP/1.1 200"));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let idle = daemon
                .state
                .conn_pool
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .idle;
            if idle > 0 {
                break;
            }
            assert!(Instant::now() < deadline, "warm worker never became idle");
            thread::sleep(Duration::from_millis(5));
        }

        const BURST: usize = 8;
        let barrier = Arc::new(Barrier::new(BURST + 1));
        let mut handles = Vec::with_capacity(BURST);
        for _ in 0..BURST {
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let mut stream = TcpStream::connect(addr).expect("connect burst SSE");
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                barrier.wait();
                let request = format!(
                    "GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n\r\n"
                );
                stream.write_all(request.as_bytes()).unwrap();
                stream.flush().unwrap();
                let mut raw = Vec::new();
                let mut chunk = [0u8; 512];
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&chunk[..n]);
                            let text = String::from_utf8_lossy(&raw);
                            if text.starts_with("HTTP/1.1 200")
                                && text.contains("text/event-stream")
                                && text.contains(": ping")
                            {
                                return true;
                            }
                        }
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            break;
                        }
                        Err(_) => break,
                    }
                }
                false
            }));
        }
        barrier.wait();
        for handle in handles {
            assert!(
                handle.join().expect("SSE client thread"),
                "burst SSE connection was stranded or did not receive its initial ping"
            );
        }
        drop(daemon);
    }
}
