// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon lifecycle management mirroring `src/daemon/lifecycle.ts`:
//! spawn lock, PID ownership (liveness + process start token), launchd
//! LaunchAgent plist (macOS) / detached process spawn (other platforms),
//! log rotation, restart throttling, opt-out sentinel and stop attribution.

#![allow(dead_code)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use super::http;
use super::paths::{
    atomic_write_string, canonical_compare_path, ensure_global_dirs, file_mtime_ms, format_iso_ms,
    now_iso8601, parse_iso_ms, passwd_home_dir, resolve_user_home, Paths,
};

pub const PLIST_LABEL: &str = "com.trace-mcp.server";
pub const PLIST_VERSION: u32 = 5;
pub const PLIST_EXIT_TIMEOUT_SEC: u32 = 30;
pub const PLIST_MAX_FILES: u32 = 4096;
pub const PLIST_MARKER: &str = "trace-mcp plist v5";
const SERVICE_PORT: u16 = 3741;
const ISOLATED_SERVICE_ERROR: &str =
    "Use a separate TRACE_MCP_DATA_DIR to manage an isolated daemon";
/// Minimum cooldown between live daemon restarts (TRA-1954).
pub const RESTART_COOLDOWN_MS: i64 = 10 * 60 * 1000;
/// Wait window for a provably-alive-but-unresponsive daemon (TRA-237).
pub const ALIVE_DAEMON_BACKOFF_MS: u64 = 180_000;
/// Stale age for the cross-surface daemon spawn lock.
pub const SPAWN_LOCK_STALE_MS: i64 = 30_000;
/// Size-capped log rotation threshold.
pub const DAEMON_LOG_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// How often a serving daemon checks its own log size.
pub const DAEMON_LOG_ROTATE_INTERVAL: Duration = Duration::from_secs(60);
/// How often a serving daemon re-asserts its own `daemon.pid` (TRA-525).
pub const PID_REASSERT_INTERVAL: Duration = Duration::from_secs(30);
/// Bounded hard-exit deadline for graceful daemon shutdown.
pub const DAEMON_SHUTDOWN_DEADLINE_MS: u64 = 20_000;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Result of [`ensure_daemon`] / [`restart_daemon`].
#[derive(Debug, Clone, Default)]
pub struct EnsureResult {
    pub ok: bool,
    pub already_running: bool,
    pub error: Option<String>,
    pub strategy: Option<&'static str>,
    pub throttled: bool,
}

impl EnsureResult {
    fn failure(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            ..Default::default()
        }
    }

    fn success(strategy: &'static str) -> Self {
        Self {
            ok: true,
            strategy: Some(strategy),
            ..Default::default()
        }
    }
}

pub fn valid_pid(pid: i64) -> bool {
    (1..=i32::MAX as i64).contains(&pid)
}

/// Liveness probe (`kill(pid, 0)`; EPERM means alive but not ours).
pub fn process_alive(pid: i64) -> bool {
    if !valid_pid(pid) {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Capture an opaque process-start token (Linux jiffies or POSIX `lstart`).
pub fn capture_process_start_token(pid: i64) -> Option<String> {
    if !valid_pid(pid) {
        return None;
    }
    if cfg!(target_os = "linux") {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let close_paren = stat.rfind(')')?;
        let fields: Vec<&str> = stat.get(close_paren + 2..)?.split_whitespace().collect();
        let starttime = fields.get(19)?;
        if starttime.is_empty() || !starttime.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        return Some(format!("linux:{starttime}"));
    }
    if cfg!(target_os = "windows") {
        return None;
    }
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(format!("posix:{text}"))
    }
}

/// Parsed `daemon.pid` payload: line 1 PID, optional line 2 identity token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidFilePayload {
    pub pid: i64,
    pub token: Option<String>,
}

pub fn parse_pid_file(content: &str) -> Option<PidFilePayload> {
    let mut lines = content.lines();
    let first = lines.next()?.trim();
    // JS `parseInt` tolerates trailing junk; accept a leading signed integer.
    let mut end = 0usize;
    let bytes = first.as_bytes();
    if matches!(bytes.first(), Some(b'+') | Some(b'-')) {
        end = 1;
    }
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == 0 || (end == 1 && matches!(bytes.first(), Some(b'+') | Some(b'-'))) {
        return None;
    }
    let pid = first.get(..end)?.parse::<i64>().ok()?;
    let token = lines
        .next()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    Some(PidFilePayload { pid, token })
}

/// Ownership verdict for a PID file's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidOwnership {
    pub ok: bool,
    pub pid: Option<i64>,
    pub reason: Option<&'static str>,
}

/// Verify the PID file names a live process still holding the recorded
/// identity token (legacy token-less files pass on liveness alone).
pub fn verify_pid_file_ownership(content: &str) -> PidOwnership {
    let Some(parsed) = parse_pid_file(content) else {
        return PidOwnership {
            ok: false,
            pid: None,
            reason: Some("unparseable"),
        };
    };
    if !process_alive(parsed.pid) {
        return PidOwnership {
            ok: false,
            pid: Some(parsed.pid),
            reason: Some("dead"),
        };
    }
    let Some(recorded) = parsed.token else {
        return PidOwnership {
            ok: true,
            pid: Some(parsed.pid),
            reason: None,
        };
    };
    let Some(current) = capture_process_start_token(parsed.pid) else {
        return PidOwnership {
            ok: true,
            pid: Some(parsed.pid),
            reason: None,
        };
    };
    if current == recorded {
        PidOwnership {
            ok: true,
            pid: Some(parsed.pid),
            reason: None,
        }
    } else {
        PidOwnership {
            ok: false,
            pid: Some(parsed.pid),
            reason: Some("pid-reused"),
        }
    }
}

fn pid_file_path(paths: &Paths) -> &Path {
    &paths.daemon_pid_path
}

pub fn write_pid_file(paths: &Paths, pid: i64, token: Option<&str>) -> std::io::Result<()> {
    let body = match token {
        Some(token) => format!("{pid}\n{token}\n"),
        None => format!("{pid}\n"),
    };
    atomic_write_string(pid_file_path(paths), &body, Some(0o600))
}

/// Read the registered pid only when ownership verifies; otherwise discard the
/// stale/reused file (mirrors TS `readDaemonPid`).
pub fn read_daemon_pid(paths: &Paths) -> Option<i64> {
    let raw = fs::read_to_string(pid_file_path(paths)).ok()?;
    let verdict = verify_pid_file_ownership(&raw);
    if verdict.ok {
        return verdict.pid;
    }
    let _ = fs::remove_file(pid_file_path(paths));
    None
}

/// Raw registered pid without liveness verification (inventory / doctor).
pub fn read_registered_daemon_pid(paths: &Paths) -> Option<i64> {
    let raw = fs::read_to_string(pid_file_path(paths)).ok()?;
    let parsed = parse_pid_file(&raw)?;
    valid_pid(parsed.pid).then_some(parsed.pid)
}

/// Write this process's own PID registration.
pub fn write_own_daemon_pid_file(paths: &Paths) {
    if let Some(parent) = pid_file_path(paths).parent() {
        let _ = fs::create_dir_all(parent);
    }
    let pid = std::process::id() as i64;
    let token = capture_process_start_token(pid);
    let _ = write_pid_file(paths, pid, token.as_deref());
}

/// Re-assert this process's PID registration when the file went missing or
/// was overwritten by another process (idempotent).
pub fn reassert_own_daemon_pid_file(paths: &Paths) {
    if let Ok(raw) = fs::read_to_string(pid_file_path(paths)) {
        if parse_pid_file(&raw).map(|p| p.pid) == Some(std::process::id() as i64) {
            return;
        }
    }
    write_own_daemon_pid_file(paths);
}

/// Remove `daemon.pid` on graceful shutdown.
pub fn clear_own_daemon_pid_file(paths: &Paths) {
    let _ = fs::remove_file(pid_file_path(paths));
}

/// Remove `daemon.pid` only when it still names `pid`.
pub fn clear_daemon_pid_file_if_owner(paths: &Paths, pid: i64) -> bool {
    if !valid_pid(pid) {
        return false;
    }
    let Ok(raw) = fs::read_to_string(pid_file_path(paths)) else {
        return false;
    };
    if parse_pid_file(&raw).map(|p| p.pid) != Some(pid) {
        return false;
    }
    fs::remove_file(pid_file_path(paths)).is_ok()
}

/// True when `daemon.pid` names a live, ownership-verified process.
pub fn is_daemon_process_alive(paths: &Paths) -> bool {
    read_daemon_pid(paths).is_some()
}

// ── Spawn lock (cross-surface single-instance token) ────────────────────

pub fn spawn_lock_path(paths: &Paths) -> PathBuf {
    paths.home.join("daemon-spawn.lock")
}

fn write_lock_payload(paths: &Paths) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    let mut file = opts.open(spawn_lock_path(paths))?;
    let pid = std::process::id() as i64;
    let payload = match capture_process_start_token(pid) {
        Some(token) => format!("{pid}\n{token}\n"),
        None => format!("{pid}\n"),
    };
    file.write_all(payload.as_bytes())
}

fn is_alive_with_token(pid: i64, token: Option<&str>) -> bool {
    if !process_alive(pid) {
        return false;
    }
    let Some(token) = token else {
        return true;
    };
    match capture_process_start_token(pid) {
        Some(current) => current == token,
        None => true,
    }
}

/// Acquire the daemon spawn lock (`O_EXCL` creation with stale takeover).
pub fn acquire_spawn_lock(paths: &Paths) -> bool {
    let _ = fs::create_dir_all(&paths.home);
    if write_lock_payload(paths).is_ok() {
        return true;
    }
    let path = spawn_lock_path(paths);
    let Ok(meta) = fs::metadata(&path) else {
        return false;
    };
    let age = now_ms() - file_mtime_ms(&meta);
    let dead = match fs::read_to_string(&path) {
        Ok(raw) => match parse_pid_file(&raw) {
            Some(parsed) => !is_alive_with_token(parsed.pid, parsed.token.as_deref()),
            None => true,
        },
        Err(_) => true,
    };
    if !(dead || age > SPAWN_LOCK_STALE_MS) {
        return false;
    }
    let _ = fs::remove_file(&path);
    write_lock_payload(paths).is_ok()
}

/// Release the spawn lock when it still names this process.
pub fn release_spawn_lock(paths: &Paths) {
    let Ok(raw) = fs::read_to_string(spawn_lock_path(paths)) else {
        return;
    };
    if parse_pid_file(&raw).map(|p| p.pid) == Some(std::process::id() as i64) {
        let _ = fs::remove_file(spawn_lock_path(paths));
    }
}

// ── Opt-out sentinel ────────────────────────────────────────────────────

pub fn is_daemon_disabled(paths: &Paths) -> bool {
    paths.daemon_disabled_path.exists()
}

pub fn disable_daemon(paths: &Paths, reason: &str) {
    let _ = fs::create_dir_all(&paths.home);
    let payload = json!({ "reason": reason, "disabledAt": now_iso8601() });
    let _ = super::paths::atomic_write_json(&paths.daemon_disabled_path, &payload, None);
}

pub fn enable_daemon(paths: &Paths) {
    if paths.daemon_disabled_path.exists() {
        let _ = fs::remove_file(&paths.daemon_disabled_path);
    }
}

// ── Restart throttle marker ─────────────────────────────────────────────

pub fn read_restart_marker(paths: &Paths) -> Option<i64> {
    let raw = fs::read_to_string(&paths.restart_marker_path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('{') {
        let value: Value = serde_json::from_str(&format!("{{{rest}")).ok()?;
        if let Some(ts) = value.get("restartedAt").and_then(Value::as_f64) {
            return Some(ts as i64);
        }
        if let Some(iso) = value.get("iso").and_then(Value::as_str) {
            return parse_iso_ms(iso);
        }
        return None;
    }
    if let Ok(num) = trimmed.parse::<f64>() {
        if num.is_finite() {
            return Some(num as i64);
        }
    }
    parse_iso_ms(trimmed)
}

pub fn write_restart_marker(paths: &Paths) {
    let now = now_ms();
    let payload = json!({
        "restartedAt": now,
        "iso": format_iso_ms(now),
        "pid": std::process::id(),
    });
    let _ = super::paths::atomic_write_json(&paths.restart_marker_path, &payload, None);
}

/// Pure throttling check for a restart against the recorded timestamp.
pub fn should_throttle_live_restart(
    last_restart_at: Option<i64>,
    now: i64,
    cooldown_ms: i64,
) -> bool {
    let Some(last) = last_restart_at else {
        return false;
    };
    let diff = now - last;
    if diff < 0 {
        return -diff < cooldown_ms;
    }
    diff < cooldown_ms
}

pub fn should_throttle_restart_for(
    is_alive: bool,
    last_restart_at: Option<i64>,
    force: bool,
    now: i64,
) -> bool {
    if force || !is_alive {
        return false;
    }
    should_throttle_live_restart(last_restart_at, now, RESTART_COOLDOWN_MS)
}

// ── Log rotation ────────────────────────────────────────────────────────

/// Spawn-point rotation: rename `daemon.log` → `daemon.log.1` (only safe while
/// no daemon holds the inode open).
pub fn rotate_daemon_log_if_large(paths: &Paths, max_bytes: u64) {
    let log = &paths.daemon_log_path;
    let Ok(meta) = fs::metadata(log) else {
        return;
    };
    if meta.len() <= max_bytes {
        return;
    }
    let rotated = PathBuf::from(format!("{}.1", log.display()));
    let _ = fs::remove_file(&rotated);
    let _ = fs::rename(log, &rotated);
}

/// In-daemon copytruncate rotation: copy to `.1` then truncate in place.
pub fn rotate_daemon_log_in_place(log: &Path, max_bytes: u64) {
    let Ok(meta) = fs::metadata(log) else {
        return;
    };
    if meta.len() <= max_bytes {
        return;
    }
    let rotated = PathBuf::from(format!("{}.1", log.display()));
    if fs::copy(log, &rotated).is_err() {
        return;
    }
    if let Ok(file) = OpenOptions::new().write(true).open(log) {
        let _ = file.set_len(0);
    }
}

/// Append one pino-shaped NDJSON record straight to `daemon.log`.
pub fn append_daemon_log(paths: &Paths, msg: &str, fields: &[(&str, Value)]) {
    let mut record = Map::new();
    record.insert("level".to_string(), json!(30));
    record.insert("time".to_string(), json!(now_ms()));
    record.insert("pid".to_string(), json!(std::process::id()));
    record.insert("name".to_string(), json!("trace-mcp"));
    for (key, value) in fields {
        record.insert((*key).to_string(), value.clone());
    }
    record.insert("msg".to_string(), json!(msg));
    let line = match serde_json::to_string(&Value::Object(record)) {
        Ok(text) => text,
        Err(_) => return,
    };
    if let Some(parent) = paths.daemon_log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.daemon_log_path)
    {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

fn requester_fields() -> Vec<(&'static str, Value)> {
    let args: Vec<String> = std::env::args().skip(1).take(4).collect();
    vec![
        ("requesterPid", json!(std::process::id())),
        ("requesterPpid", json!(ppid())),
        ("requesterArgs", json!(args)),
        (
            "managedBy",
            json!(std::env::var("TRACE_MCP_MANAGED_BY").unwrap_or_else(|_| "cli".to_string())),
        ),
    ]
}

fn ppid() -> i64 {
    #[cfg(unix)]
    {
        unsafe { libc::getppid() as i64 }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Record who asked for a stop/restart (TRA-850).
pub fn log_lifecycle_request(paths: &Paths, action: &str) {
    let mut fields: Vec<(&str, Value)> = vec![("action", json!(action))];
    fields.extend(requester_fields());
    append_daemon_log(paths, &format!("Daemon {action} requested"), &fields);
}

/// Record a launchctl call that kills the running daemon (TRA-850).
pub fn log_launchd_action(paths: &Paths, action: &str, via: &str) {
    let mut fields: Vec<(&str, Value)> = vec![("action", json!(action)), ("via", json!(via))];
    fields.extend(requester_fields());
    append_daemon_log(paths, &format!("Daemon {action} requested"), &fields);
}

// ── launchd LaunchAgent (macOS) ─────────────────────────────────────────

fn service_login_home() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("USERPROFILE")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from);
    }
    passwd_home_dir()
}

// The launchd label is scoped to the login user. A detached daemon also needs
// separate state because the PID file and opt-out are shared across ports.
fn uses_shared_state(paths: &Paths) -> bool {
    let home = service_login_home().unwrap_or_else(resolve_user_home);
    let state = canonical_compare_path(&paths.home);
    [".trace", ".trace-mcp"]
        .iter()
        .any(|name| canonical_compare_path(&home.join(name)) == state)
}

fn can_manage_service(paths: &Paths, port: u16) -> bool {
    if port != SERVICE_PORT
        || paths.default_daemon_port != SERVICE_PORT
        || std::env::var("TRACE_MCP_NO_DAEMON").as_deref() == Ok("1")
    {
        return false;
    }
    let home = if cfg!(target_os = "macos") {
        let Some(home) = service_login_home() else {
            return false;
        };
        home
    } else {
        service_login_home().unwrap_or_else(resolve_user_home)
    };
    canonical_compare_path(&resolve_user_home()) == canonical_compare_path(&home)
        && paths.home == trace_core::normalize_abs(&home.join(".trace"))
}

pub fn daemon_management_error(paths: &Paths, port: u16) -> Option<&'static str> {
    (!can_manage_service(paths, port) && uses_shared_state(paths)).then_some(ISOLATED_SERVICE_ERROR)
}

pub fn launchd_plist_path() -> PathBuf {
    resolve_user_home()
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{PLIST_LABEL}.plist"))
}

fn launchd_domain() -> String {
    #[cfg(unix)]
    let uid = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let uid = 0;
    format!("gui/{uid}")
}

fn path_env_for(binary_path: &Path) -> String {
    let dir = binary_path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{dir}:/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin")
}

/// Generate the LaunchAgent plist byte-for-byte matching TS `generatePlist`
/// (and the desktop app's `packages/app/src/main/daemon-plist.ts`).
pub fn generate_plist(binary_path: &Path, paths: &Paths, port: u16) -> String {
    let env_path = path_env_for(binary_path);
    let bin = binary_path.to_string_lossy();
    let is_js = bin.ends_with(".js") || bin.ends_with(".mjs") || bin.ends_with(".cjs");
    let prog_args: Vec<String> = if is_js {
        let node = std::env::var("NODE").unwrap_or_else(|_| "node".to_string());
        vec![
            node,
            bin.into_owned(),
            "serve-http".to_string(),
            "--port".to_string(),
            port.to_string(),
        ]
    } else {
        vec![
            bin.into_owned(),
            "serve-http".to_string(),
            "--port".to_string(),
            port.to_string(),
        ]
    };
    let prog_args_xml = prog_args
        .iter()
        .map(|arg| format!("    <string>{arg}</string>"))
        .collect::<Vec<_>>()
        .join("\n");
    let log_path = paths.daemon_log_path.to_string_lossy();
    let home = paths.home.to_string_lossy();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- {PLIST_MARKER} -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{PLIST_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{prog_args_xml}
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{env_path}</string>
    <key>TRACE_MCP_MANAGED_BY</key>
    <string>launchd</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ThrottleInterval</key>
  <integer>5</integer>
  <key>ExitTimeOut</key>
  <integer>{PLIST_EXIT_TIMEOUT_SEC}</integer>
  <key>SoftResourceLimits</key>
  <dict>
    <key>NumberOfFiles</key>
    <integer>{PLIST_MAX_FILES}</integer>
  </dict>
  <key>HardResourceLimits</key>
  <dict>
    <key>NumberOfFiles</key>
    <integer>{PLIST_MAX_FILES}</integer>
  </dict>
  <key>StandardOutPath</key>
  <string>{log_path}</string>
  <key>StandardErrorPath</key>
  <string>{log_path}</string>
  <key>WorkingDirectory</key>
  <string>{home}</string>
</dict>
</plist>
"#
    )
}

pub fn is_plist_current() -> bool {
    fs::read_to_string(launchd_plist_path())
        .map(|contents| contents.contains(PLIST_MARKER))
        .unwrap_or(false)
}

/// Resolve the binary the LaunchAgent should execute.
pub fn resolve_trace_mcp_binary() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("TRACE_MCP_BIN_PATH") {
        if !explicit.trim().is_empty() {
            return Ok(PathBuf::from(explicit));
        }
    }
    std::env::current_exe().map_err(|err| format!("Cannot resolve trace-mcp binary: {err}"))
}

fn install_plist(paths: &Paths, port: u16) -> Result<(), String> {
    let binary = resolve_trace_mcp_binary()?;
    let path = launchd_plist_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(&path, generate_plist(&binary, paths, port)).map_err(|err| err.to_string())
}

fn run_quiet(cmd: &str, args: &[&str]) -> (bool, String) {
    match Command::new(cmd).args(args).output() {
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            (out.status.success(), stderr)
        }
        Err(err) => (false, err.to_string()),
    }
}

/// `launchctl list <label>` → loaded?
pub fn is_plist_loaded() -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = Command::new("launchctl")
        .args(["list", PLIST_LABEL])
        .output()
        .ok()?;
    if !out.status.success() {
        return Some(false);
    }
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Some(!combined.contains("Could not find service"))
}

fn bootout_plist(paths: &Paths, via: &str) {
    log_launchd_action(paths, "bootout", via);
    let plist = launchd_plist_path();
    let plist_str = plist.to_string_lossy().into_owned();
    let domain = launchd_domain();
    let _ = run_quiet("launchctl", &["bootout", &domain, &plist_str]);
    let _ = run_quiet("launchctl", &["unload", &plist_str]);
}

fn bootstrap_plist() -> Result<(), String> {
    let plist = launchd_plist_path();
    let plist_str = plist.to_string_lossy().into_owned();
    let domain = launchd_domain();
    let (ok, stderr) = run_quiet("launchctl", &["bootstrap", &domain, &plist_str]);
    if ok {
        return Ok(());
    }
    if stderr.contains("already loaded") || stderr.contains("17: File exists") {
        return Ok(());
    }
    let (legacy_ok, legacy_err) = run_quiet("launchctl", &["load", &plist_str]);
    if legacy_ok {
        return Ok(());
    }
    Err(if stderr.is_empty() {
        legacy_err
    } else {
        stderr
    })
}

fn kickstart_plist(paths: &Paths, via: &str) -> Result<(), String> {
    log_launchd_action(paths, "kickstart", via);
    let target = format!("{}/{}", launchd_domain(), PLIST_LABEL);
    let (ok, stderr) = run_quiet("launchctl", &["kickstart", "-k", &target]);
    if ok {
        Ok(())
    } else {
        Err(stderr)
    }
}

fn ensure_plist_installed(paths: &Paths, port: u16, via: &str) -> (bool, Option<String>, bool) {
    let exists = launchd_plist_path().exists();
    let current = exists && is_plist_current();
    if current {
        return (true, None, false);
    }
    if exists {
        bootout_plist(paths, &format!("{via}: stale plist regenerated"));
    }
    match install_plist(paths, port) {
        Ok(()) => (true, None, true),
        Err(err) => (false, Some(err), false),
    }
}

fn ensure_daemon_mac(paths: &Paths, port: u16) -> EnsureResult {
    rotate_daemon_log_if_large(paths, DAEMON_LOG_MAX_BYTES);
    let (install_ok, install_err, regenerated) =
        ensure_plist_installed(paths, port, "ensureDaemon");
    if !install_ok {
        return EnsureResult::failure(install_err.unwrap_or_else(|| "unknown".to_string()));
    }
    if !regenerated && is_plist_loaded() == Some(true) {
        return EnsureResult::success("launchd");
    }
    match bootstrap_plist() {
        Ok(()) => EnsureResult::success("launchd"),
        Err(err) => EnsureResult::failure(err),
    }
}

fn stop_daemon_mac(paths: &Paths) {
    if !launchd_plist_path().exists() {
        return;
    }
    bootout_plist(paths, "stopDaemon");
}

fn restart_daemon_mac(paths: &Paths, port: u16) -> EnsureResult {
    rotate_daemon_log_if_large(paths, DAEMON_LOG_MAX_BYTES);
    let (install_ok, install_err, _) = ensure_plist_installed(paths, port, "restartDaemon");
    if !install_ok {
        return EnsureResult::failure(install_err.unwrap_or_else(|| "unknown".to_string()));
    }
    if let Err(err) = bootstrap_plist() {
        return EnsureResult::failure(err);
    }
    match kickstart_plist(paths, "restartDaemon") {
        Ok(()) => EnsureResult::success("launchd"),
        Err(err) => EnsureResult::failure(err),
    }
}

// ── Detached process (Windows / Linux / fallback) ───────────────────────

fn stop_daemon_by_pid(paths: &Paths) {
    let Some(pid) = read_daemon_pid(paths) else {
        return;
    };
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    let _ = fs::remove_file(pid_file_path(paths));
}

fn ensure_daemon_generic(paths: &Paths, port: u16) -> EnsureResult {
    if read_daemon_pid(paths).is_some() {
        return EnsureResult {
            ok: true,
            already_running: true,
            strategy: Some("already-running"),
            ..Default::default()
        };
    }
    if let Err(err) = fs::create_dir_all(&paths.home) {
        return EnsureResult::failure(format!("Cannot create state dir: {err}"));
    }
    rotate_daemon_log_if_large(paths, DAEMON_LOG_MAX_BYTES);
    let log = match OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.daemon_log_path)
    {
        Ok(file) => file,
        Err(err) => return EnsureResult::failure(format!("Cannot open log: {err}")),
    };
    let binary = match resolve_trace_mcp_binary() {
        Ok(binary) => binary,
        Err(err) => return EnsureResult::failure(err),
    };
    let log_err = match log.try_clone() {
        Ok(file) => file,
        Err(err) => return EnsureResult::failure(format!("Cannot open log: {err}")),
    };
    let mut command = Command::new(&binary);
    command
        .args(["serve-http", "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .current_dir(&paths.home)
        .env("TRACE_MCP_DATA_DIR", &paths.home)
        .env("TRACE_MCP_HOME", &paths.home)
        .env("TRACE_MCP_MANAGED_BY", "spawn");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return EnsureResult::failure(format!("Spawn failed: {err}")),
    };
    let pid = child.id() as i64;
    let token = capture_process_start_token(pid);
    let _ = write_pid_file(paths, pid, token.as_deref());
    drop(child);
    EnsureResult::success("detached")
}

fn restart_daemon_generic(paths: &Paths, port: u16) -> EnsureResult {
    stop_daemon_by_pid(paths);
    ensure_daemon_generic(paths, port)
}

// ── Public API ──────────────────────────────────────────────────────────

/// Start the daemon if it is not already running.
pub fn ensure_daemon(paths: &Paths, port: u16) -> EnsureResult {
    if http::get_json(port, "/health", 500).is_some() {
        return EnsureResult {
            ok: true,
            already_running: true,
            strategy: Some("already-running"),
            ..Default::default()
        };
    }
    if is_daemon_disabled(paths) {
        return EnsureResult {
            ok: false,
            error: Some("daemon disabled by opt-out".to_string()),
            strategy: Some("none"),
            ..Default::default()
        };
    }
    let manage_service = can_manage_service(paths, port);
    if !manage_service && uses_shared_state(paths) {
        return EnsureResult::failure(ISOLATED_SERVICE_ERROR.to_string());
    }
    let _ = ensure_global_dirs(paths);
    if cfg!(target_os = "macos") && manage_service {
        return ensure_daemon_mac(paths, port);
    }
    ensure_daemon_generic(paths, port)
}

/// Stop the daemon and sweep stray `serve-http` processes for the default installation.
pub fn stop_daemon(paths: &Paths) -> Result<Vec<i64>, &'static str> {
    let manage_service = can_manage_service(paths, paths.default_daemon_port);
    if !manage_service && uses_shared_state(paths) {
        return Err(ISOLATED_SERVICE_ERROR);
    }
    disable_daemon(paths, "trace-mcp daemon stop");
    log_lifecycle_request(paths, "stop");
    if cfg!(target_os = "macos") && manage_service && launchd_plist_path().exists() {
        stop_daemon_mac(paths);
        // Verify/unlink the registration so a stale or reused PID file does
        // not outlive the stop.
        let _ = read_daemon_pid(paths);
    } else {
        stop_daemon_by_pid(paths);
    }
    if manage_service {
        return Ok(super::daemon_inventory::signal_daemons(libc::SIGTERM));
    }
    Ok(Vec::new())
}

/// Restart the daemon, throttled when alive and recently restarted unless
/// `force` is set (TRA-1954).
pub fn restart_daemon(paths: &Paths, port: u16, force: bool) -> EnsureResult {
    let manage_service = can_manage_service(paths, port);
    if !manage_service && uses_shared_state(paths) {
        return EnsureResult::failure(ISOLATED_SERVICE_ERROR.to_string());
    }
    enable_daemon(paths);
    let is_alive = is_daemon_process_alive(paths);
    let last = read_restart_marker(paths);
    if should_throttle_restart_for(is_alive, last, force, now_ms()) {
        return EnsureResult {
            ok: true,
            throttled: true,
            already_running: true,
            strategy: Some("already-running"),
            ..Default::default()
        };
    }
    log_lifecycle_request(paths, "restart");
    let result = if cfg!(target_os = "macos") && manage_service {
        restart_daemon_mac(paths, port)
    } else {
        restart_daemon_generic(paths, port)
    };
    if result.ok {
        write_restart_marker(paths);
    }
    result
}

/// Poll `/health` until the daemon responds or the timeout elapses.
pub fn wait_for_daemon_up(port: u16, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if http::get_json(port, "/health", 500).is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ── launchd last-exit post-mortem (TRA-267) ─────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchdLastExit {
    pub exit_code: Option<i32>,
    pub reason: Option<String>,
    pub runs: Option<u32>,
}

/// Parse the relevant lines out of `launchctl print <domain>/<label>`.
pub fn parse_launchd_last_exit(print_output: &str) -> LaunchdLastExit {
    let mut out = LaunchdLastExit::default();
    for line in print_output.lines() {
        let trimmed = line.trim();
        let lower_prefix = trimmed;
        if lower_prefix.starts_with("last exit code")
            || lower_prefix.starts_with("last exit status")
        {
            if let Some((_, value)) = trimmed.split_once('=') {
                let digits: String = value
                    .trim()
                    .chars()
                    .take_while(|c| *c == '-' || c.is_ascii_digit())
                    .collect();
                if let Ok(code) = digits.parse::<i32>() {
                    out.exit_code = Some(code);
                }
            }
        } else if lower_prefix.starts_with("last exit reason") {
            if let Some((_, value)) = trimmed.split_once('=') {
                let reason = value.trim();
                if !reason.is_empty() {
                    out.reason = Some(reason.to_string());
                }
            }
        } else if lower_prefix.starts_with("runs") {
            if let Some((_, value)) = trimmed.split_once('=') {
                let digits: String = value
                    .trim()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(runs) = digits.parse::<u32>() {
                    out.runs = Some(runs);
                }
            }
        }
    }
    out
}

/// Read launchd's record of the daemon's last exit (macOS only).
pub fn get_launchd_last_exit() -> Option<LaunchdLastExit> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let target = format!("{}/{}", launchd_domain(), PLIST_LABEL);
    let out = Command::new("launchctl")
        .args(["print", &target])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let parsed = parse_launchd_last_exit(&String::from_utf8_lossy(&out.stdout));
    if parsed.exit_code.is_none() && parsed.reason.is_none() {
        return None;
    }
    Some(parsed)
}

fn signal_name_for(code: i32) -> Option<&'static str> {
    #[cfg(unix)]
    {
        let known: &[(&str, i32)] = &[
            ("SIGHUP", libc::SIGHUP),
            ("SIGINT", libc::SIGINT),
            ("SIGQUIT", libc::SIGQUIT),
            ("SIGILL", libc::SIGILL),
            ("SIGTRAP", libc::SIGTRAP),
            ("SIGABRT", libc::SIGABRT),
            ("SIGBUS", libc::SIGBUS),
            ("SIGFPE", libc::SIGFPE),
            ("SIGKILL", libc::SIGKILL),
            ("SIGSEGV", libc::SIGSEGV),
            ("SIGPIPE", libc::SIGPIPE),
            ("SIGALRM", libc::SIGALRM),
            ("SIGTERM", libc::SIGTERM),
        ];
        known
            .iter()
            .find(|(_, n)| *n == code)
            .map(|(name, _)| *name)
    }
    #[cfg(not(unix))]
    {
        let _ = code;
        None
    }
}

/// Human-readable lines for `daemon status`.
pub fn format_launchd_last_exit(info: Option<&LaunchdLastExit>) -> Vec<String> {
    let Some(info) = info else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    if let Some(code) = info.exit_code {
        let hint = if code != 0 {
            signal_name_for(code)
                .map(|name| {
                    format!(
                        " (possibly {name} — launchd reports a signalled death and a plain exit code alike)"
                    )
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        lines.push(format!("  Last exit (launchd): code {code}{hint}"));
    }
    if let Some(reason) = &info.reason {
        lines.push(format!("  Last exit reason: {reason}"));
    }
    if let Some(runs) = info.runs {
        lines.push(format!("  launchd start count: {runs}"));
    }
    lines
}

// ── Stop attribution (TRA-850 / TRA-809) ────────────────────────────────

pub fn process_comm(pid: i64) -> Option<String> {
    if !valid_pid(pid) || cfg!(target_os = "windows") {
        return None;
    }
    if cfg!(target_os = "linux") {
        let text = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        let trimmed = text.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return None;
    }
    Path::new(&text)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// Collect best-effort context about who is stopping this daemon.
pub fn describe_stop_context(paths: &Paths) -> Map<String, Value> {
    let mut ctx = Map::new();
    let parent = ppid();
    ctx.insert("ppid".to_string(), json!(parent));
    match process_comm(parent) {
        Some(comm) => {
            ctx.insert("parentComm".to_string(), json!(comm));
        }
        None => {
            ctx.insert("parentComm".to_string(), Value::Null);
        }
    }
    ctx.insert(
        "managedBy".to_string(),
        json!(std::env::var("TRACE_MCP_MANAGED_BY").unwrap_or_else(|_| "cli".to_string())),
    );
    let raw = fs::read_to_string(pid_file_path(paths)).ok();
    let owner = match raw {
        Some(raw) => match parse_pid_file(&raw) {
            Some(parsed) if valid_pid(parsed.pid) => {
                if parsed.pid == std::process::id() as i64 {
                    json!("self")
                } else {
                    json!(parsed.pid)
                }
            }
            _ => json!("unparseable"),
        },
        None => json!("missing"),
    };
    ctx.insert("pidFileOwner".to_string(), owner);
    if let Ok(meta) = fs::metadata(launchd_plist_path()) {
        let age_sec = ((now_ms() - file_mtime_ms(&meta)).max(0)) / 1000;
        ctx.insert("plistAgeSec".to_string(), json!(age_sec));
    }
    if cfg!(target_os = "macos") {
        let target = format!("{}/{}", launchd_domain(), PLIST_LABEL);
        if let Ok(out) = Command::new("launchctl").args(["print", &target]).output() {
            if out.status.success() {
                let parsed = parse_launchd_last_exit(&String::from_utf8_lossy(&out.stdout));
                if let Some(runs) = parsed.runs {
                    ctx.insert("launchdRuns".to_string(), json!(runs));
                }
                if let Some(code) = parsed.exit_code {
                    ctx.insert("launchdLastExit".to_string(), json!(code));
                }
                if let Some(reason) = parsed.reason {
                    ctx.insert("launchdLastExitReason".to_string(), json!(reason));
                }
            }
        }
    }
    ctx
}

/// Log the previous run's launchd post-mortem at daemon start (TRA-421).
pub fn log_previous_exit(paths: &Paths) {
    let Some(info) = get_launchd_last_exit() else {
        return;
    };
    let mut fields: Vec<(&str, Value)> = Vec::new();
    if let Some(code) = info.exit_code {
        fields.push(("exitCode", json!(code)));
    }
    if let Some(reason) = &info.reason {
        fields.push(("exitReason", json!(reason)));
    }
    if let Some(runs) = info.runs {
        fields.push(("launchdRuns", json!(runs)));
    }
    append_daemon_log(
        paths,
        "Previous daemon run exited (launchd post-mortem)",
        &fields,
    );
}

/// Whether `entry_path` lives inside a dev checkout (`.git` within 4 levels).
pub fn is_dev_checkout_entry(entry_path: &Path) -> bool {
    let mut dir = entry_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    for _ in 0..4 {
        if dir.join(".git").exists() {
            return true;
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => return false,
        }
    }
    false
}

/// True when the install path is an ephemeral one-shot location.
pub fn is_ephemeral_install(entry_path: &Path) -> bool {
    crate::launcher::is_ephemeral_install_path(entry_path)
}

/// Resolve `path.resolve` semantics for an entry path.
fn abs_entry(entry_path: &Path) -> PathBuf {
    if entry_path.is_absolute() {
        trace_core::normalize_abs(entry_path)
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        trace_core::normalize_abs(&cwd.join(entry_path))
    }
}

fn find_multica_task_root(entry_path: &str, cwd: &str) -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = Vec::new();
    if !entry_path.is_empty() {
        if let Some(parent) = abs_entry(Path::new(entry_path)).parent() {
            starts.push(parent.to_path_buf());
        }
    }
    if !cwd.is_empty() {
        starts.push(abs_entry(Path::new(cwd)));
    }
    for start in starts {
        let mut dir = start;
        loop {
            let owner = dir.join(".task_owner");
            if let Ok(raw) = fs::read_to_string(&owner) {
                if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                    if let Some(task_id) = value.get("task_id").and_then(Value::as_str) {
                        if !task_id.is_empty() {
                            return Some(dir);
                        }
                    }
                }
            }
            match dir.parent() {
                Some(parent) if parent != dir => dir = parent.to_path_buf(),
                _ => break,
            }
        }
    }
    None
}

/// Refuse unsupervised daemon runs inside a Multica task.
pub fn multica_task_daemon_refusal(
    entry_path: &str,
    cwd: &str,
    explicitly_allowed: bool,
) -> Option<String> {
    if explicitly_allowed || find_multica_task_root(entry_path, cwd).is_none() {
        return None;
    }
    Some(
        "trace serve-http cannot run directly inside a Multica task: the process can outlive the task.\n\
Use a supervised `multica env start` service with TRACE_MCP_ALLOW_EPHEMERAL_DAEMON=1. \
For a short test with the same override, stop the exact child PID before the task ends."
            .to_string(),
    )
}

/// Fail-closed startup refusal for `serve-http` from an ephemeral install.
pub fn ephemeral_serve_http_refusal(entry_path: &str, explicitly_allowed: bool) -> Option<String> {
    if explicitly_allowed || entry_path.is_empty() {
        return None;
    }
    let abs = abs_entry(Path::new(entry_path));
    if !is_ephemeral_install(&abs) {
        return None;
    }
    if is_dev_checkout_entry(&abs) {
        return None;
    }
    Some(format!(
        "trace serve-http refuses to start from an ephemeral install path:\n  {}\nThe live daemon must run from a stable install (global npm root or ~/.trace/bin). Reinstall trace-mcp globally and restart the daemon (TRA-1807).",
        abs.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    fn paths_for(tmp: &TempDir) -> Paths {
        let home = trace_core::normalize_abs(tmp.path());
        let mut paths = Paths::resolve();
        paths.home = home.clone();
        paths.daemon_log_path = home.join("daemon.log");
        paths.daemon_disabled_path = home.join("daemon.disabled");
        paths.daemon_pid_path = home.join("daemon.pid");
        paths.restart_marker_path = home.join("daemon-restart.marker");
        paths
    }

    #[test]
    fn spawn_lock_acquire_release_and_stale_takeover() {
        let tmp = TempDir::new("spawn-lock");
        let paths = paths_for(&tmp);
        assert!(acquire_spawn_lock(&paths));
        // Same process re-acquire fails while fresh.
        assert!(!acquire_spawn_lock(&paths));
        release_spawn_lock(&paths);
        assert!(!spawn_lock_path(&paths).exists());

        // Dead holder is reclaimed.
        fs::write(spawn_lock_path(&paths), "999999999\nposix:dead\n").unwrap();
        assert!(acquire_spawn_lock(&paths));
        release_spawn_lock(&paths);
    }

    #[test]
    fn pid_file_roundtrip_and_reused_pid_rejected() {
        let tmp = TempDir::new("pid-file");
        let paths = paths_for(&tmp);
        write_own_daemon_pid_file(&paths);
        let raw = fs::read_to_string(&paths.daemon_pid_path).unwrap();
        let parsed = parse_pid_file(&raw).unwrap();
        assert_eq!(parsed.pid, std::process::id() as i64);
        assert!(verify_pid_file_ownership(&raw).ok);
        assert_eq!(read_daemon_pid(&paths), Some(std::process::id() as i64));

        // Wrong token on a live pid -> rejected and file removed.
        fs::write(
            &paths.daemon_pid_path,
            format!("{}\nposix:wrong\n", std::process::id()),
        )
        .unwrap();
        assert_eq!(read_daemon_pid(&paths), None);
        assert!(!paths.daemon_pid_path.exists());
    }

    #[test]
    fn restart_throttle_policy() {
        assert!(!should_throttle_restart_for(true, None, false, 10_000));
        assert!(!should_throttle_restart_for(false, Some(1), false, 10_000));
        assert!(!should_throttle_restart_for(true, Some(1), true, 10_000));
        assert!(should_throttle_restart_for(
            true,
            Some(10_000 - 1000),
            false,
            10_000
        ));
        assert!(!should_throttle_restart_for(
            true,
            Some(10_000 - RESTART_COOLDOWN_MS),
            false,
            10_000
        ));
        // Slight future skew within cooldown still throttles.
        assert!(should_throttle_restart_for(
            true,
            Some(10_500),
            false,
            10_000
        ));
    }

    #[test]
    fn restart_marker_roundtrip() {
        let tmp = TempDir::new("restart-marker");
        let paths = paths_for(&tmp);
        assert_eq!(read_restart_marker(&paths), None);
        write_restart_marker(&paths);
        let read = read_restart_marker(&paths).unwrap();
        assert!((read - now_ms()).abs() < 2000);
        fs::write(&paths.restart_marker_path, "plain-garbage").unwrap();
        assert_eq!(read_restart_marker(&paths), None);
        fs::write(&paths.restart_marker_path, "12345").unwrap();
        assert_eq!(read_restart_marker(&paths), Some(12345));
    }

    #[test]
    fn opt_out_sentinel_json_and_clear() {
        let tmp = TempDir::new("opt-out");
        let paths = paths_for(&tmp);
        assert!(!is_daemon_disabled(&paths));
        disable_daemon(&paths, "test reason");
        assert!(is_daemon_disabled(&paths));
        let value: Value =
            serde_json::from_str(&fs::read_to_string(&paths.daemon_disabled_path).unwrap())
                .unwrap();
        assert_eq!(value["reason"], "test reason");
        assert!(value["disabledAt"].is_string());
        enable_daemon(&paths);
        assert!(!is_daemon_disabled(&paths));
    }

    #[test]
    fn log_rotation_spawn_and_in_place() {
        let tmp = TempDir::new("log-rotate");
        let paths = paths_for(&tmp);
        fs::write(&paths.daemon_log_path, "hello world").unwrap();
        rotate_daemon_log_if_large(&paths, 5);
        assert!(!paths.daemon_log_path.exists());
        assert!(PathBuf::from(format!("{}.1", paths.daemon_log_path.display())).exists());

        fs::write(&paths.daemon_log_path, "0123456789").unwrap();
        rotate_daemon_log_in_place(&paths.daemon_log_path, 5);
        assert_eq!(fs::read_to_string(&paths.daemon_log_path).unwrap(), "");
        assert_eq!(
            fs::read_to_string(format!("{}.1", paths.daemon_log_path.display())).unwrap(),
            "0123456789"
        );
    }

    #[test]
    fn launchd_plist_matches_marker_and_policy() {
        let tmp = TempDir::new("plist");
        let paths = paths_for(&tmp);
        let plist = generate_plist(Path::new("/usr/local/bin/trace"), &paths, 3741);
        assert!(plist.contains("<!-- trace-mcp plist v5 -->"));
        assert!(plist.contains("<string>com.trace-mcp.server</string>"));
        assert!(plist.contains("<string>serve-http</string>"));
        assert!(plist.contains("<string>--port</string>"));
        assert!(plist.contains("<string>3741</string>"));
        assert!(plist.contains("<key>ExitTimeOut</key>"));
        assert!(plist.contains("<integer>30</integer>"));
        assert!(plist.contains("<key>NumberOfFiles</key>\n    <integer>4096</integer>"));
        assert!(plist.contains(&format!(
            "<key>StandardOutPath</key>\n  <string>{}</string>",
            paths.daemon_log_path.display()
        )));
        assert!(plist.contains(&format!(
            "<key>WorkingDirectory</key>\n  <string>{}</string>",
            paths.home.display()
        )));
        assert!(plist.contains("<key>TRACE_MCP_MANAGED_BY</key>\n    <string>launchd</string>"));
    }

    #[test]
    fn launchd_last_exit_parse_and_format() {
        let output =
            "state = running\n\truns = 7\nlast exit code = 9\nlast exit reason = Killed: 9\n";
        let parsed = parse_launchd_last_exit(output);
        assert_eq!(parsed.exit_code, Some(9));
        assert_eq!(parsed.reason.as_deref(), Some("Killed: 9"));
        assert_eq!(parsed.runs, Some(7));
        let lines = format_launchd_last_exit(Some(&parsed));
        assert!(lines[0].contains("Last exit (launchd): code 9"));
        assert!(lines[0].contains("possibly SIGKILL"));
        assert!(lines[1].contains("Last exit reason: Killed: 9"));
        assert_eq!(lines[2], "  launchd start count: 7");
        assert!(format_launchd_last_exit(None).is_empty());
        assert!(format_launchd_last_exit(Some(&LaunchdLastExit::default())).is_empty());

        let legacy = parse_launchd_last_exit("last exit status = 0\n");
        assert_eq!(legacy.exit_code, Some(0));
        let lines = format_launchd_last_exit(Some(&legacy));
        assert_eq!(lines, vec!["  Last exit (launchd): code 0"]);
    }

    #[test]
    fn append_daemon_log_is_ndjson() {
        let tmp = TempDir::new("append-log");
        let paths = paths_for(&tmp);
        append_daemon_log(
            &paths,
            "Daemon stop requested",
            &[("action", json!("stop"))],
        );
        let raw = fs::read_to_string(&paths.daemon_log_path).unwrap();
        let value: Value = serde_json::from_str(raw.trim()).unwrap();
        assert_eq!(value["msg"], "Daemon stop requested");
        assert_eq!(value["action"], "stop");
        assert_eq!(value["name"], "trace-mcp");
        assert_eq!(value["pid"], std::process::id());
    }

    #[test]
    fn ephemeral_and_multica_refusals() {
        let tmp = TempDir::new("refusal");
        let sandbox = tmp.path().join("multica-task-123").join("dist");
        fs::create_dir_all(&sandbox).unwrap();
        let entry = sandbox.join("cli.js");
        fs::write(&entry, "").unwrap();
        let refusal =
            ephemeral_serve_http_refusal(entry.to_string_lossy().as_ref(), false).expect("refusal");
        assert!(refusal.contains("refuses to start from an ephemeral install path"));
        assert!(ephemeral_serve_http_refusal(entry.to_string_lossy().as_ref(), true).is_none());

        // Multica task guard triggers on `.task_owner` in an ancestor.
        let task_root = tmp.path().join("task-root");
        fs::create_dir_all(task_root.join("sub")).unwrap();
        fs::write(task_root.join(".task_owner"), r#"{"task_id":"abc"}"#).unwrap();
        let refusal = multica_task_daemon_refusal(
            "",
            task_root.join("sub").to_string_lossy().as_ref(),
            false,
        )
        .expect("multica refusal");
        assert!(refusal.contains("cannot run directly inside a Multica task"));
        assert!(multica_task_daemon_refusal(
            "",
            task_root.join("sub").to_string_lossy().as_ref(),
            true
        )
        .is_none());
    }

    #[test]
    fn dev_checkout_detection() {
        let tmp = TempDir::new("dev-checkout");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("dist")).unwrap();
        let entry = repo.join("dist").join("cli.js");
        fs::write(&entry, "").unwrap();
        assert!(is_dev_checkout_entry(&entry));
    }
}
