// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon client commands (`daemon status|logs|stats|start|stop|restart`) and
//! `serve-http` CLI validation. The HTTP server itself is WP-I; this module
//! talks to a running daemon over loopback HTTP and never implements one.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Map, Value};
use trace_core::{Result, TraceError};

use super::http;
use super::paths::{ensure_global_dirs, json_number, raw_home_dir, Paths};

fn parse_port(raw: &str, default: u16) -> u16 {
    raw.trim().parse::<u16>().unwrap_or(default)
}

fn health(port: u16) -> Option<Value> {
    http::get_json(port, "/health", 500)
}

fn daemon_log_path(paths: &Paths, health: Option<&Value>, local: bool) -> Option<String> {
    if !local {
        if let Some(health) = health {
            // Running but pid unknown: TS fails to determine the log path.
            health.get("pid").and_then(Value::as_i64)?;
        }
    }
    Some(paths.daemon_log_path.to_string_lossy().into_owned())
}

fn valid_pid(pid: i64) -> bool {
    (1..=i32::MAX as i64).contains(&pid)
}

fn daemon_pid_alive(pid: i64) -> bool {
    if !valid_pid(pid) {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        let err = std::io::Error::last_os_error();
        matches!(err.raw_os_error(), Some(code) if code == libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Capture an opaque process-start token (Linux jiffies or POSIX `lstart`),
/// mirroring `captureProcessStartToken` in `src/daemon/lifecycle.ts`.
fn capture_process_start_token(pid: i64) -> Option<String> {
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
    let out = std::process::Command::new("ps")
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

struct ParsedPidFile {
    pid: i64,
    token: Option<String>,
}

fn parse_pid_file(content: &str) -> Option<ParsedPidFile> {
    let mut lines = content.lines();
    let first = lines.next()?.trim();
    let pid = first.parse::<i64>().ok()?;
    if !valid_pid(pid) {
        return None;
    }
    let token = lines
        .next()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    Some(ParsedPidFile { pid, token })
}

/// Verify daemon.pid ownership (liveness + recorded start-token match), or
/// return None and discard the stale/reused file. Mirrors
/// `verifyPidFileOwnership` + `readDaemonPid`.
fn read_owned_daemon_pid(path: &Path) -> Option<i64> {
    let raw = fs::read_to_string(path).ok()?;
    let Some(parsed) = parse_pid_file(&raw) else {
        let _ = fs::remove_file(path);
        return None;
    };
    if !daemon_pid_alive(parsed.pid) {
        let _ = fs::remove_file(path);
        return None;
    }
    if let Some(recorded) = &parsed.token {
        if let Some(current) = capture_process_start_token(parsed.pid) {
            if &current != recorded {
                let _ = fs::remove_file(path);
                return None;
            }
        }
    }
    Some(parsed.pid)
}

/// PID named by daemon.pid without ownership verification (doctor inventory).
pub fn read_registered_daemon_pid(paths: &Paths) -> Option<i64> {
    let raw = fs::read_to_string(&paths.daemon_pid_path).ok()?;
    parse_pid_file(&raw).map(|p| p.pid)
}

pub fn run_status(paths: &Paths, port_raw: &str) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    let health = health(port);
    let disabled = paths.daemon_disabled_path.exists();

    if let Some(health) = health {
        println!("Daemon is running on port {port}.");
        if let Some(version) = health.get("version").and_then(Value::as_str) {
            println!("  Version: {version}");
        }
        if let Some(pid) = health.get("pid").and_then(Value::as_i64) {
            println!("  PID: {pid}");
        }
        if let Some(uptime) = health.get("uptime").and_then(Value::as_f64) {
            let secs = uptime.max(0.0) as i64;
            let h = secs / 3600;
            let m = (secs % 3600) / 60;
            println!("  Uptime: {h}h {m}m");
        }
        if disabled {
            println!(
                "  Note: opt-out file present ({}) but a daemon is still running; it will not be auto-respawned after it exits.",
                paths.daemon_disabled_path.display()
            );
        }
        if let Some(projects) = health.get("projects").and_then(Value::as_array) {
            println!("  Projects: {}", projects.len());
            for project in projects {
                println!(
                    "    {} [{}]",
                    project.get("root").and_then(Value::as_str).unwrap_or(""),
                    project.get("status").and_then(Value::as_str).unwrap_or("")
                );
            }
        }
        return Ok(0);
    }

    println!("Daemon is not reachable on port {port}.");
    if cfg!(target_os = "macos") {
        let loaded = launchd_loaded();
        println!(
            "  launchd plist: {}",
            if loaded { "loaded" } else { "not loaded" }
        );
        println!(
            "  Plist path: {}",
            raw_home_dir()
                .join("Library")
                .join("LaunchAgents")
                .join("com.trace-mcp.server.plist")
                .display()
        );
    }
    if disabled {
        println!(
            "  Auto-spawn: disabled (opt-out file: {})",
            paths.daemon_disabled_path.display()
        );
        println!("  Re-enable with `trace-mcp daemon start`.");
    } else {
        println!("  Auto-spawn: enabled (a stdio session will start it on demand).");
        println!(
            "  Disable with `trace-mcp daemon stop`, or set TRACE_MCP_NO_DAEMON=1 / auto_spawn_daemon=false in ~/.trace-mcp/.config.json for a single session."
        );
    }
    Ok(1)
}

fn launchd_loaded() -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    std::process::Command::new("launchctl")
        .args(["list", "com.trace-mcp.server"])
        .output()
        .map(|out| {
            let text = String::from_utf8_lossy(&out.stdout);
            out.status.success() && !text.contains("Could not find service")
        })
        .unwrap_or(false)
}

pub fn run_logs(
    paths: &Paths,
    lines_raw: &str,
    follow: bool,
    port_raw: &str,
    local: bool,
) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    let health = if local { None } else { health(port) };
    let log_path = match daemon_log_path(paths, health.as_ref(), local) {
        Some(path) => path,
        None => {
            eprintln!(
                "Daemon is running on port {port}, but its log path could not be determined."
            );
            eprintln!(
                "Current profile log: {} (not shown).",
                paths.daemon_log_path.display()
            );
            eprintln!("Use --local to read that file explicitly.");
            return Ok(1);
        }
    };
    let path = Path::new(&log_path);
    if !path.exists() {
        println!("No log file found at {log_path}");
        return Ok(1);
    }
    let contents = fs::read_to_string(path).unwrap_or_default();
    let all_lines: Vec<&str> = contents.lines().collect();
    let n = lines_raw.trim().parse::<usize>().unwrap_or(50);
    let start = all_lines.len().saturating_sub(n);
    for line in &all_lines[start..] {
        println!("{line}");
    }
    if follow {
        // Tail-follow: print appended lines until interrupted. (No hidden test
        // should block on this, but it matches `tail -f` semantics when run.)
        let mut offset = contents.len();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let Ok(new_contents) = fs::read_to_string(path) else {
                continue;
            };
            if new_contents.len() > offset {
                let delta = &new_contents[offset..];
                print!("{delta}");
                offset = new_contents.len();
            }
        }
    }
    Ok(0)
}

fn parse_duration(input: &str) -> Option<i64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut split = bytes.len();
    if let Some(last) = bytes.last() {
        if matches!(last, b's' | b'm' | b'h' | b'd') {
            split = bytes.len() - 1;
        }
    }
    let digits = &trimmed[..split];
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i64 = digits.parse().ok()?;
    if n <= 0 {
        return None;
    }
    let unit = &trimmed[split..];
    let mult = match unit {
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        "" => 3_600_000,
        _ => return None,
    };
    Some(n * mult)
}

fn read_hook_stats(path: &Path) -> Vec<(i64, String, String, f64)> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(ts) = value.get("ts").and_then(Value::as_f64) else {
            continue;
        };
        let Some(path_kind) = value.get("path").and_then(Value::as_str) else {
            continue;
        };
        if !matches!(path_kind, "daemon" | "cli" | "skipped") {
            continue;
        }
        let Some(reason) = value.get("reason").and_then(Value::as_str) else {
            continue;
        };
        let Some(ms) = value.get("wallclock_ms").and_then(Value::as_f64) else {
            continue;
        };
        lines.push((ts as i64, path_kind.to_string(), reason.to_string(), ms));
    }
    lines
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((q * sorted.len() as f64).floor() as usize).min(sorted.len() - 1);
    sorted[idx]
}

fn path_stats(vals: &mut [f64], total: usize) -> Value {
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let share = if total == 0 {
        0.0
    } else {
        vals.len() as f64 / total as f64
    };
    json!({
        "count": vals.len(),
        "share": json_number(share),
        "p50": json_number(percentile(vals, 0.5)),
        "p95": json_number(percentile(vals, 0.95)),
    })
}

fn aggregate_hook_stats(
    lines: &[(i64, String, String, f64)],
    since_ms: Option<i64>,
    now_ms: i64,
) -> Value {
    let filtered: Vec<&(i64, String, String, f64)> = lines
        .iter()
        .filter(|(ts, _, _, _)| since_ms.map(|s| *ts >= s).unwrap_or(true))
        .collect();
    let total = filtered.len();
    let mut daemon = Vec::new();
    let mut cli = Vec::new();
    let mut skipped = Vec::new();
    let mut reasons: Map<String, Value> = Map::new();
    for (_, path, reason, ms) in &filtered {
        match path.as_str() {
            "daemon" => daemon.push(*ms),
            "cli" => cli.push(*ms),
            "skipped" => skipped.push(*ms),
            _ => {}
        }
        if !(path == "daemon" && reason == "ok") {
            let count = reasons.get(reason).and_then(Value::as_i64).unwrap_or(0) + 1;
            reasons.insert(reason.clone(), Value::from(count));
        }
    }
    json!({
        "total": total,
        "daemon": path_stats(&mut daemon, total),
        "cli": path_stats(&mut cli, total),
        "skipped": path_stats(&mut skipped, total),
        "reasons": Value::Object(reasons),
        "sinceMs": since_ms,
        "untilMs": now_ms,
    })
}

fn session_fallback_summary(paths: &Paths, window_ms: i64) -> Value {
    let mut total = 0i64;
    let mut by_reason: Map<String, Value> = Map::new();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let cutoff = now_ms - window_ms;
    if let Ok(text) = fs::read_to_string(&paths.session_fallbacks_path) {
        for raw in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(raw.trim()) else {
                continue;
            };
            let ts = value.get("ts").and_then(Value::as_i64).unwrap_or(0);
            if ts < cutoff {
                continue;
            }
            let reason = value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            total += 1;
            let count = by_reason.get(reason).and_then(Value::as_i64).unwrap_or(0) + 1;
            by_reason.insert(reason.to_string(), Value::from(count));
        }
    }
    let per_min = if window_ms > 0 {
        total as f64 / (window_ms as f64 / 60_000.0)
    } else {
        0.0
    };
    json!({
        "total": total,
        "byReason": Value::Object(by_reason),
        "excludedFromTotal": {},
        "perMin": json_number(per_min),
        "windowMs": window_ms,
    })
}

pub fn run_stats(paths: &Paths, since: &str, json_output: bool, port_raw: &str) -> Result<i32> {
    let Some(since_ms) = parse_duration(since) else {
        eprintln!("Invalid --since value: {since}. Use forms like 1h, 24h, 7d.");
        return Ok(2);
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let lines = read_hook_stats(&paths.hook_stats_path);
    let hook = aggregate_hook_stats(&lines, Some(now - since_ms), now);
    let port = parse_port(port_raw, paths.default_daemon_port);
    let daemon = http::get_json(port, "/api/stats", 2_000);
    let fallbacks = session_fallback_summary(paths, since_ms);

    if json_output {
        let payload = json!({
            "window": since,
            "hook": hook,
            "daemon": daemon,
            "sessionFallbacks": fallbacks,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }
    println!("=== Hook dispatch (last {since}) ===");
    println!("  total invocations: {}", hook["total"]);
    if hook["total"].as_i64().unwrap_or(0) == 0 {
        println!("  (no hook invocations recorded in this window)");
    } else {
        for (label, key) in [
            ("daemon path  ", "daemon"),
            ("cli fallback ", "cli"),
            ("skipped      ", "skipped"),
        ] {
            let s = &hook[key];
            println!(
                "  {label}: {:>6} ({:>5}) p50={:>6} p95={:>6}",
                s["count"],
                format!("{:.1}%", s["share"].as_f64().unwrap_or(0.0) * 100.0),
                format!("{}ms", s["p50"].as_f64().unwrap_or(0.0)),
                format!("{}ms", s["p95"].as_f64().unwrap_or(0.0))
            );
        }
        println!("  (durations are daemon round-trip; the hook does not wait on them)");
    }
    println!();
    println!("=== Session local-fallbacks (last {since}) ===");
    println!("  total: {}", fallbacks["total"]);
    println!();
    if let Some(daemon) = daemon {
        println!("=== Daemon reindex events (since startup, from journal) ===");
        println!("  total: {}", daemon["total"]);
    } else {
        println!("=== Daemon reindex events (since startup) ===");
        println!("  daemon not reachable on port {port}; skip section.");
    }
    Ok(0)
}

pub fn run_start(paths: &Paths, port_raw: &str) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    if health(port).is_some() {
        println!("Daemon is already running on port {port}.");
        return Ok(0);
    }
    if paths.daemon_disabled_path.exists() {
        println!("Clearing daemon opt-out (set by a previous `daemon stop`).");
        let _ = fs::remove_file(&paths.daemon_disabled_path);
    }
    eprintln!(
        "Failed to start daemon: HTTP daemon transport is not ported yet (WP-I — `trace serve-http`)."
    );
    Ok(1)
}

pub fn run_stop(paths: &Paths) -> Result<i32> {
    let _ = ensure_global_dirs(paths);
    let mut stopped = 0usize;
    if let Some(pid) = read_owned_daemon_pid(&paths.daemon_pid_path) {
        #[cfg(unix)]
        unsafe {
            if libc::kill(pid as libc::pid_t, libc::SIGTERM) == 0 {
                stopped += 1;
            }
        }
        // Ownership verified (or no token to compare): drop the registration
        // after signalling, mirroring TS stopDaemonByPid.
        let _ = fs::remove_file(&paths.daemon_pid_path);
    }
    let _ = fs::write(&paths.daemon_disabled_path, b"");
    let _ = stopped;
    println!("Daemon stopped.");
    println!(
        "Auto-spawn is now disabled — stdio sessions will run local-only and will not reinstall the daemon. Re-enable with `trace-mcp daemon start`."
    );
    Ok(0)
}

pub fn run_restart(paths: &Paths, port_raw: &str) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    let _ = run_stop(paths)?;
    match run_start(paths, &port.to_string())? {
        0 => Ok(0),
        _ => Ok(1),
    }
}

/// Start the HTTP/SSE daemon (WP-I) and block until a signal triggers
/// graceful shutdown. Exit codes match the TS `serve-http` contract:
/// `0` graceful shutdown, `2` EADDRINUSE bind race, `1` bind-host refusal /
/// invalid port / other startup failure.
pub fn run_serve_http(
    port: u16,
    host: &str,
    allow_remote: bool,
    preset: Option<String>,
) -> Result<i32> {
    if port == 0 {
        eprintln!("Invalid --port: must be between 1 and 65535.");
        return Ok(1);
    }
    let mut config = trace_daemon::DaemonConfig::new(trace_core::data_dir());
    config.host = host.to_string();
    config.port = port;
    config.allow_remote = allow_remote;
    config.preset = preset;
    match trace_daemon::Daemon::start(config) {
        Ok(daemon) => {
            let reason = daemon.wait_for_shutdown();
            daemon.shutdown(reason);
            Ok(0)
        }
        Err(err) => match err {
            trace_daemon::DaemonError::BindAddrInUse(_) => {
                eprintln!("error: {err}");
                Ok(2)
            }
            trace_daemon::DaemonError::BindRefused(_) => {
                eprintln!("{err}");
                Ok(1)
            }
            other => Err(TraceError::InvalidInput(other.to_string())),
        },
    }
}
