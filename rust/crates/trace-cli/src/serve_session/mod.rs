// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Rust stdio session parity with the TS `StdioSession` router:
//!
//! - proxy to a reachable daemon's `/mcp` by default (`?project=`,
//!   `?worktree=`, `?surface=full&preset=`), applying the session's preset at
//!   the proxy boundary;
//! - announce the session via `/api/projects` + `/api/clients` and unregister
//!   it on exit;
//! - fall back to an in-process `trace_mcp::Server` with zero downtime when
//!   the daemon is unreachable, disappears mid-session, or wedges: a failed
//!   proxy send is rescued by replaying the same frame through the local
//!   backend, so the client never sees a disconnected session.

mod client;
mod entry;
mod filter;
mod local;
mod proxy;
mod watcher;

pub use entry::try_run_stdio;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use trace_mcp::{AgentBehavior, ServerOptions, Verbosity};

use crate::commands::config::{self, Config};
use crate::commands::paths::Paths;

use filter::SessionSurface;
use local::LocalBackend;
use proxy::{ProxyBackend, ProxyOptions, SendError};
use watcher::{PollingDaemonWatcher, WatcherEvent};

const DEFAULT_PROXY_INITIALIZE_TIMEOUT_MS: u64 = 1_000;
const DEFAULT_PROXY_WARMUP_GRACE_MS: u64 = 20_000;
/// Consecutive live-`/health` send failures before promoting anyway (TRA-1997).
const PROXY_SEND_TRANSIENT_STREAK_LIMIT: u32 = 3;
/// A session pinned off a wedged daemon re-checks whether it serves MCP again.
const DISABLED_DAEMON_RECHECK: Duration = Duration::from_millis(60_000);
/// Daemon `/health` poll cadence (`PollingDaemonWatcher` defaults).
const DEFAULT_POLL_INTERVAL_MS: u64 = 10_000;
/// State must persist this long before a stable change is reported.
const DEFAULT_STABILITY_MS: u64 = 30_000;

struct SessionConfig {
    paths: Paths,
    root: PathBuf,
    db_path: PathBuf,
    daemon_port: u16,
    surface: SessionSurface,
    local_options: ServerOptions,
    client_id: String,
    init_timeout_ms: u64,
    warmup_grace_ms: u64,
    poll_interval: Duration,
    stability: Duration,
    local_only: bool,
    ownership: client::DataDirOwnership,
}

enum ActiveBackend {
    Proxy(ProxyBackend),
    Local(LocalBackend),
}

struct Session {
    cfg: SessionConfig,
    active: Option<ActiveBackend>,
    watcher: Option<PollingDaemonWatcher>,
    tx: Option<Sender<WatcherEvent>>,
    events: Receiver<WatcherEvent>,
    cached_initialize: Option<Value>,
    proxy_streak: u32,
    proxy_disabled: bool,
    disabled_daemon_pid: Option<i64>,
    disabled_at: Option<Instant>,
    shutting_down: bool,
}

impl Session {
    fn new(cfg: SessionConfig, tx: Sender<WatcherEvent>, events: Receiver<WatcherEvent>) -> Self {
        Self {
            cfg,
            active: None,
            watcher: None,
            tx: Some(tx),
            events,
            cached_initialize: None,
            proxy_streak: 0,
            proxy_disabled: false,
            disabled_daemon_pid: None,
            disabled_at: None,
            shutting_down: false,
        }
    }

    fn active_kind(&self) -> &'static str {
        match &self.active {
            Some(ActiveBackend::Proxy(_)) => "proxy",
            Some(ActiveBackend::Local(_)) => "local",
            None => "none",
        }
    }

    fn bootstrap(&mut self) -> trace_core::Result<()> {
        let port = self.cfg.daemon_port;
        if self.cfg.local_only {
            self.tx.take();
            self.active = Some(ActiveBackend::Local(self.build_local()?));
            eprintln!("trace-mcp (rust): daemon disabled — running local-only (stdio)");
            return Ok(());
        }
        let daemon_active = client::probe_owned_readiness(port, &self.cfg.ownership).is_some();
        if let Some(tx) = self.tx.take() {
            let watcher = PollingDaemonWatcher::start(
                port,
                daemon_active,
                self.cfg.poll_interval,
                self.cfg.stability,
                self.cfg.ownership.clone(),
                tx,
            );
            self.watcher = Some(watcher);
        }
        if daemon_active {
            match self.build_proxy() {
                Ok(proxy) => {
                    self.active = Some(ActiveBackend::Proxy(proxy));
                    eprintln!(
                        "trace-mcp (rust): daemon reachable on 127.0.0.1:{port} — using proxy mode"
                    );
                }
                Err(err) => {
                    eprintln!(
                        "trace-mcp (rust): proxy backend failed to start, falling back to local mode: {}",
                        err.message
                    );
                    self.active = Some(ActiveBackend::Local(self.build_local()?));
                }
            }
        } else {
            self.active = Some(ActiveBackend::Local(self.build_local()?));
        }
        Ok(())
    }

    fn build_proxy(&self) -> Result<ProxyBackend, SendError> {
        let mut proxy = ProxyBackend::new(ProxyOptions {
            port: self.cfg.daemon_port,
            paths: self.cfg.paths.clone(),
            requested_root: self.cfg.root.to_string_lossy().into_owned(),
            client_id: self.cfg.client_id.clone(),
            preset_name: self.cfg.surface.preset_name.clone(),
            filter: Arc::clone(&self.cfg.surface.filter),
            initialize_frame: self.cached_initialize.clone(),
            init_timeout_ms: self.cfg.init_timeout_ms,
            warmup_grace_ms: self.cfg.warmup_grace_ms,
        });
        proxy.start()?;
        Ok(proxy)
    }

    fn build_local(&self) -> trace_core::Result<LocalBackend> {
        LocalBackend::new(
            &self.cfg.root,
            &self.cfg.db_path,
            self.cfg.local_options.clone(),
        )
    }

    fn fail_frame(&self, msg: &Value, message: &str) -> Vec<Value> {
        match msg.get("id").filter(|id| !id.is_null()) {
            Some(id) => vec![json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32603, "message": message },
            })],
            None => Vec::new(),
        }
    }

    /// Handle one client frame (already parsed from stdin), returning the
    /// frames to write to stdout in order.
    fn handle_client_message(&mut self, msg: Value) -> Vec<Value> {
        if proxy::is_initialize_request(&msg) {
            self.cached_initialize = Some(msg.clone());
        }
        self.drain_watcher_events();
        self.maybe_readopt();

        let is_initialize = proxy::is_initialize_request(&msg);
        let Some(active) = self.active.take() else {
            return Vec::new();
        };
        match active {
            ActiveBackend::Local(local) => {
                let frames = local.send(&msg);
                self.active = Some(ActiveBackend::Local(local));
                frames
            }
            ActiveBackend::Proxy(mut proxy) => match proxy.send(&msg) {
                Ok(frames) => {
                    // Any delivered result proves the backend serves again; a
                    // synthetic error never resets the transient streak.
                    if frames.iter().any(|frame| frame.get("result").is_some()) {
                        self.proxy_streak = 0;
                    }
                    self.active = Some(ActiveBackend::Proxy(proxy));
                    frames
                }
                Err(err) if is_initialize => {
                    // The daemon answered /health but would not complete the
                    // handshake — serve this session in-process instead.
                    eprintln!(
                        "trace-mcp (rust): proxy initialize failed ({}) — falling back to local mode",
                        err.message
                    );
                    proxy.stop();
                    match self.build_local() {
                        Ok(local) => {
                            self.proxy_streak = 0;
                            let frames = local.send(&msg);
                            self.active = Some(ActiveBackend::Local(local));
                            frames
                        }
                        Err(build_err) => {
                            eprintln!(
                                "trace-mcp (rust): local fallback could not be built: {build_err}"
                            );
                            let frames = self
                                .fail_frame(&msg, &format!("Backend send failed: {}", err.message));
                            self.active = Some(ActiveBackend::Proxy(proxy));
                            frames
                        }
                    }
                }
                Err(err) => {
                    if msg.get("id").filter(|id| !id.is_null()).is_none() {
                        // A notification has no client waiting on a reply:
                        // like the router, log and drop it rather than
                        // rescuing (which would promote to local mode).
                        eprintln!(
                            "trace-mcp (rust): proxy notification send failed: {}",
                            err.message
                        );
                        self.active = Some(ActiveBackend::Proxy(proxy));
                        Vec::new()
                    } else {
                        let (backend, frames) = self.rescue_proxy_send(proxy, &msg, &err);
                        self.active = Some(backend);
                        frames
                    }
                }
            },
        }
    }

    /// A request whose send to the daemon threw: promote to local mode and
    /// replay the frame there, except when `/health` answers (alive-but-slow
    /// daemon) — then stay on the proxy and fail only this request, up to a
    /// streak of `PROXY_SEND_TRANSIENT_STREAK_LIMIT`, after which the daemon
    /// is treated as wedged and the session is pinned off it.
    fn rescue_proxy_send(
        &mut self,
        proxy: ProxyBackend,
        msg: &Value,
        err: &SendError,
    ) -> (ActiveBackend, Vec<Value>) {
        if self.proxy_disabled {
            let frames = self.fail_frame(msg, &format!("Backend send failed: {}", err.message));
            return (ActiveBackend::Proxy(proxy), frames);
        }
        let readiness = client::probe_proxy_readiness(self.cfg.daemon_port, &self.cfg.ownership);
        if readiness.is_some() && self.proxy_streak < PROXY_SEND_TRANSIENT_STREAK_LIMIT - 1 {
            self.proxy_streak += 1;
            eprintln!(
                "trace-mcp (rust): proxy send failed but daemon answers /health — staying on proxy ({}/{}): {}",
                self.proxy_streak, PROXY_SEND_TRANSIENT_STREAK_LIMIT, err.message
            );
            let frames = self.fail_frame(msg, &format!("Backend send failed: {}", err.message));
            return (ActiveBackend::Proxy(proxy), frames);
        }
        let wedged = readiness.is_some();
        if wedged {
            self.proxy_disabled = true;
            self.disabled_daemon_pid = readiness.as_ref().and_then(|ready| ready.pid);
            self.disabled_at = Some(Instant::now());
        }
        eprintln!(
            "trace-mcp (rust): proxy send failed ({}) — promoting to local mode (wedged: {wedged})",
            err.message
        );
        match self.build_local() {
            Ok(local) => {
                proxy.stop();
                let frames = local.send(msg);
                self.proxy_streak = 0;
                (ActiveBackend::Local(local), frames)
            }
            Err(build_err) => {
                eprintln!("trace-mcp (rust): local-mode rescue could not be built: {build_err}");
                let frames = self.fail_frame(msg, &format!("Backend send failed: {}", err.message));
                (ActiveBackend::Proxy(proxy), frames)
            }
        }
    }

    fn drain_watcher_events(&mut self) {
        while let Ok(WatcherEvent::StableChange(active)) = self.events.try_recv() {
            self.on_daemon_state_change(active);
        }
    }

    fn on_daemon_state_change(&mut self, now_active: bool) {
        if self.shutting_down {
            return;
        }
        if now_active && self.proxy_disabled {
            return;
        }
        match (now_active, self.active_kind()) {
            (true, "proxy") => {}
            (true, _) => match self.build_proxy() {
                Ok(proxy) => {
                    self.proxy_streak = 0;
                    self.active = Some(ActiveBackend::Proxy(proxy));
                    eprintln!("trace-mcp (rust): daemon appeared — switched to proxy mode");
                }
                Err(err) => {
                    eprintln!(
                        "trace-mcp (rust): proxy backend failed to start after daemon appeared: {}",
                        err.message
                    );
                }
            },
            (false, "local") => {}
            (false, _) => match self.build_local() {
                Ok(local) => {
                    if let Some(ActiveBackend::Proxy(proxy)) = self.active.take() {
                        proxy.stop();
                    }
                    self.proxy_streak = 0;
                    self.active = Some(ActiveBackend::Local(local));
                    eprintln!("trace-mcp (rust): daemon disappeared — switched to local mode");
                }
                Err(err) => {
                    eprintln!(
                        "trace-mcp (rust): could not build local backend after daemon disappeared: {err}"
                    );
                }
            },
        }
    }

    /// A session pinned off a wedged daemon re-checks periodically whether the
    /// daemon serves `/mcp` again (or a different daemon is alive).
    fn maybe_readopt(&mut self) {
        if self.shutting_down || !self.proxy_disabled {
            return;
        }
        let Some(disabled_at) = self.disabled_at else {
            return;
        };
        if disabled_at.elapsed() < DISABLED_DAEMON_RECHECK {
            return;
        }
        // Schedule the next check from now.
        self.disabled_at = Some(Instant::now());
        let Some(readiness) =
            client::probe_owned_readiness(self.cfg.daemon_port, &self.cfg.ownership)
        else {
            return;
        };
        if readiness.starting || readiness.busy {
            return;
        }
        let restarted = readiness.pid.is_some()
            && self.disabled_daemon_pid.is_some()
            && readiness.pid != self.disabled_daemon_pid;
        let recovered = if restarted {
            true
        } else {
            let requested_root = self.cfg.root.to_string_lossy().into_owned();
            let target = proxy::resolve_proxy_project_root(&self.cfg.paths, &requested_root);
            proxy::probe_mcp_handshake(self.cfg.daemon_port, &target.root)
        };
        if !recovered {
            return;
        }
        // Re-verify ownership after recovery: /health may have been silent or
        // the daemon may have changed while the MCP handshake ran.
        let Some(confirmed) =
            client::probe_owned_readiness(self.cfg.daemon_port, &self.cfg.ownership)
        else {
            return;
        };
        if confirmed.starting || confirmed.busy {
            return;
        }
        match self.build_proxy() {
            Ok(proxy) => {
                self.active = Some(ActiveBackend::Proxy(proxy));
                self.proxy_disabled = false;
                self.disabled_daemon_pid = None;
                self.disabled_at = None;
                self.proxy_streak = 0;
                eprintln!("trace-mcp (rust): daemon serves MCP again — left local mode");
            }
            Err(err) => {
                eprintln!(
                    "trace-mcp (rust): daemon re-adoption failed: {}",
                    err.message
                );
            }
        }
    }

    fn shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        if let Some(mut watcher) = self.watcher.take() {
            watcher.stop();
        }
        if let Some(ActiveBackend::Proxy(proxy)) = self.active.take() {
            proxy.stop();
        }
    }
}

fn build_local_options(config: &Config, surface: &SessionSurface) -> ServerOptions {
    let mut options = ServerOptions::from_env();
    options.preset = Some(surface.preset_name.clone());
    options.include = surface.filter.include().to_vec();
    options.exclude = surface.filter.exclude().to_vec();
    if let Some(profile) = &config.client_profile {
        options.client_profile = Some(profile.clone());
    }
    let tools = config.raw.get("tools").and_then(Value::as_object);
    if let Some(verbosity) = tools
        .and_then(|tools| tools.get("instructions_verbosity"))
        .and_then(Value::as_str)
        .and_then(Verbosity::parse)
    {
        options.instructions_verbosity = verbosity;
    }
    if let Some(behavior) = tools
        .and_then(|tools| tools.get("agent_behavior"))
        .and_then(Value::as_str)
        .and_then(AgentBehavior::parse)
    {
        options.agent_behavior = behavior;
    }
    options
}

/// Entry point for `trace serve --stdio` (and the bare `trace` default).
pub fn run(
    root: PathBuf,
    db_path: PathBuf,
    paths: &Paths,
    preset: Option<String>,
) -> trace_core::Result<i32> {
    let config = match config::load_config(paths, Some(&root)) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("trace-mcp (rust): config warning: {err}");
            Config::default()
        }
    };
    let surface = filter::resolve_surface(&config, preset.as_deref());
    let local_options = build_local_options(&config, &surface);
    let init_timeout_ms = client::env_ms(
        "TRACE_MCP_PROXY_INITIALIZE_TIMEOUT",
        DEFAULT_PROXY_INITIALIZE_TIMEOUT_MS,
    );
    let warmup_grace_ms = client::env_ms(
        "TRACE_MCP_PROXY_WARMUP_GRACE_MS",
        DEFAULT_PROXY_WARMUP_GRACE_MS,
    );
    // `TRACE_MCP_NO_DAEMON=1` and config `auto_spawn_daemon=false` both mean
    // local-only stdio: never probe, never proxy, never spawn.
    let auto_spawn_daemon = config
        .raw
        .get("auto_spawn_daemon")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let local_only = std::env::var("TRACE_MCP_NO_DAEMON")
        .map(|value| value == "1")
        .unwrap_or(false)
        || !auto_spawn_daemon;
    let ownership =
        client::DataDirOwnership::new(paths.home.clone(), paths.daemon_pid_path.clone());
    let (tx, rx) = mpsc::channel();
    let cfg = SessionConfig {
        paths: paths.clone(),
        root: root.clone(),
        db_path: db_path.clone(),
        daemon_port: paths.default_daemon_port,
        surface,
        local_options,
        client_id: trace_daemon::uuid_v4(),
        init_timeout_ms,
        warmup_grace_ms,
        poll_interval: Duration::from_millis(DEFAULT_POLL_INTERVAL_MS),
        stability: Duration::from_millis(DEFAULT_STABILITY_MS),
        local_only,
        ownership,
    };
    // The merged config map can be large (global + project sections); keep
    // only the fields the session actually reads.
    drop(config);
    let mut session = Session::new(cfg, tx, rx);
    session.bootstrap()?;
    eprintln!(
        "trace-mcp (rust) {} serving MCP over stdio (root: {}, db: {}, mode: {}, preset: {})",
        env!("CARGO_PKG_VERSION"),
        root.display(),
        db_path.display(),
        session.active_kind(),
        session.cfg.surface.preset_name,
    );

    #[cfg(unix)]
    end_stdin_on_signal();

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut line = String::with_capacity(INITIAL_LINE_CAPACITY);
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            shrink_line_buffer(&mut line);
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(err) => {
                eprintln!("trace-mcp (rust): ignoring invalid JSON-RPC line: {err}");
                shrink_line_buffer(&mut line);
                continue;
            }
        };
        let frames = session.handle_client_message(msg);
        for frame in frames {
            serde_json::to_writer(&mut writer, &frame).map_err(|err| {
                trace_core::TraceError::Parse(format!("serialize response: {err}"))
            })?;
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
        shrink_line_buffer(&mut line);
    }
    session.shutdown();
    Ok(0)
}

/// Turns SIGTERM/SIGINT/SIGHUP into stdin EOF, so the read loop ends and
/// `shutdown` releases the daemon-side session instead of leaking it until the
/// idle TTL. Repeating a signal exits at once if shutdown is stuck.
#[cfg(unix)]
fn end_stdin_on_signal() {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    static MAIN_THREAD: AtomicUsize = AtomicUsize::new(0);
    static SEEN: AtomicU64 = AtomicU64::new(0);

    // Only async-signal-safe calls are allowed here.
    extern "C" fn on_signal(signal: libc::c_int) {
        unsafe {
            let main = MAIN_THREAD.load(Ordering::SeqCst) as libc::pthread_t;
            if libc::pthread_self() != main {
                // Only the reading thread gets its blocked read interrupted.
                libc::pthread_kill(main, signal);
                return;
            }
            let bit = 1u64 << signal;
            if SEEN.fetch_or(bit, Ordering::SeqCst) & bit != 0 {
                libc::_exit(128 + signal);
            }
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
            if null < 0 || libc::dup2(null, libc::STDIN_FILENO) < 0 {
                libc::_exit(128 + signal);
            }
            if null != libc::STDIN_FILENO {
                libc::close(null);
            }
        }
    }

    unsafe {
        MAIN_THREAD.store(libc::pthread_self() as usize, Ordering::SeqCst);
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // No SA_RESTART: a blocked read must return so it sees the new fd.
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

/// Normal MCP frames are a few KB; after one unusually large client request
/// (e.g. a big batch), release the read buffer instead of pinning it for the
/// rest of the session.
const INITIAL_LINE_CAPACITY: usize = 2 * 1024;
const MAX_RETAINED_LINE_CAPACITY: usize = 64 * 1024;

fn shrink_line_buffer(line: &mut String) {
    if line.capacity() > MAX_RETAINED_LINE_CAPACITY {
        // `shrink_to` keeps capacity at least `len()`, so release the message
        // contents first; the read loop clears the buffer at the top anyway.
        line.clear();
        line.shrink_to(INITIAL_LINE_CAPACITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_line_buffer_releases_large_message_content() {
        let mut line = String::with_capacity(256 * 1024);
        line.push_str(&"x".repeat(100 * 1024));
        shrink_line_buffer(&mut line);
        assert!(line.is_empty());
        assert!(
            line.capacity() <= MAX_RETAINED_LINE_CAPACITY,
            "large read buffer retained: {} bytes",
            line.capacity()
        );
    }

    #[test]
    fn shrink_line_buffer_keeps_small_buffer() {
        let mut line = String::with_capacity(8 * 1024);
        line.push_str("small frame");
        shrink_line_buffer(&mut line);
        assert_eq!(line, "small frame");
        assert!(line.capacity() >= 8 * 1024);
    }
}
