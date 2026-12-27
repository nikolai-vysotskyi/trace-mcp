// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon client commands (`daemon status|logs|stats|start|stop|restart`) and
//! the `serve-http` lifecycle, mirroring `src/cli/daemon.ts` and
//! `src/cli/daemon-stats.ts` (behavioral contract).

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use trace_core::{Result, TraceError};

use super::daemon_diagnostics as diag;
use super::daemon_lifecycle as lifecycle;
use super::http;
use super::paths::{ensure_global_dirs, json_number, short_path, Paths};

fn parse_port(raw: &str, default: u16) -> u16 {
    raw.trim().parse::<u16>().unwrap_or(default)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn health(port: u16) -> Option<Value> {
    http::get_json(port, "/health", 500)
}

/// Find the log file currently held open by `pid` (lsof on macOS,
/// `/proc/<pid>/fd/{1,2}` on Linux), mirroring `src/cli/daemon-log-path.ts`.
fn find_process_daemon_log(pid: i64) -> Option<String> {
    if !lifecycle::valid_pid(pid) {
        return None;
    }
    if cfg!(target_os = "macos") {
        let out = Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "1,2", "-Fn"])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if let Some(path) = line.strip_prefix('n') {
                let path = Path::new(path);
                if path.is_absolute()
                    && path.file_name().map(|n| n == "daemon.log").unwrap_or(false)
                {
                    return Some(path.to_string_lossy().into_owned());
                }
            }
        }
        return None;
    }
    if cfg!(target_os = "linux") {
        for fd in [1, 2] {
            if let Ok(target) = fs::read_link(format!("/proc/{pid}/fd/{fd}")) {
                if target.is_absolute()
                    && target
                        .file_name()
                        .map(|n| n == "daemon.log")
                        .unwrap_or(false)
                {
                    return Some(target.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

fn read_launcher_version(paths: &Paths) -> Option<String> {
    let mut env = crate::clients::ClientEnv::from_process();
    env.vars.insert(
        "TRACE_MCP_HOME".to_string(),
        paths.home.to_string_lossy().into_owned(),
    );
    let cfg = crate::launcher::read_launcher_config(&env);
    cfg.version.filter(|v| !v.is_empty())
}

fn print_launchd_post_mortems(paths: &Paths) {
    for line in lifecycle::format_launchd_last_exit(lifecycle::get_launchd_last_exit().as_ref()) {
        println!("{line}");
    }
    let stall_summary = diag::summarize_stall_alerts(&diag::read_recent_stall_alerts(
        &diag::stall_alerts_path(paths),
        10,
    ));
    for line in diag::format_stall_alerts(&stall_summary) {
        println!("{line}");
    }
    let oom = diag::read_recent_oom_crashes_with_diagnostics(diag::OomReadOptions {
        max_age_ms: Some(24 * 60 * 60 * 1000),
        ..Default::default()
    });
    for line in diag::format_oom_crashes(&oom.matched) {
        println!("{line}");
    }
}

pub fn run_status(paths: &Paths, port_raw: &str) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    let health = health(port);
    let disabled = paths.daemon_disabled_path.exists();

    if let Some(health) = health {
        println!("Daemon is running on port {port}.");
        print_launchd_post_mortems(paths);
        if let Some(version) = health.get("version").and_then(Value::as_str) {
            println!("  Version: {version}");
            let launcher_version = read_launcher_version(paths);
            let drift = diag::check_cli_daemon_version_drift(
                diag::CURRENT_CLI_VERSION,
                Some(version),
                launcher_version.as_deref(),
                true,
            );
            if drift.drift {
                if let Some(warning) = drift.warning {
                    println!("  WARNING: {warning}");
                }
                if let Some(remedy) = drift.remedy {
                    println!("  Remedy: {remedy}");
                }
            }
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
        let loaded = lifecycle::is_plist_loaded().unwrap_or(false);
        println!(
            "  launchd plist: {}",
            if loaded { "loaded" } else { "not loaded" }
        );
        println!(
            "  Plist path: {}",
            lifecycle::launchd_plist_path().display()
        );
        print_launchd_post_mortems(paths);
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

pub fn run_logs(
    paths: &Paths,
    lines_raw: &str,
    follow: bool,
    port_raw: &str,
    local: bool,
) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    let health = if local { None } else { health(port) };
    let mut log_path = paths.daemon_log_path.to_string_lossy().into_owned();
    if let Some(health) = health {
        let pid = health.get("pid").and_then(Value::as_i64);
        let daemon_log = pid.and_then(find_process_daemon_log);
        match daemon_log {
            Some(found) => {
                log_path = found;
                if log_path != paths.daemon_log_path.to_string_lossy() {
                    eprintln!("Running daemon uses a different profile. Reading {log_path}");
                    eprintln!("Current profile log: {}", paths.daemon_log_path.display());
                }
            }
            None => {
                let pid_suffix = pid.map(|pid| format!(" (PID {pid})")).unwrap_or_default();
                eprintln!(
                    "Daemon is running on port {port}, but its log path could not be determined{pid_suffix}."
                );
                eprintln!(
                    "Current profile log: {} (not shown).",
                    paths.daemon_log_path.display()
                );
                eprintln!("Use --local to read that file explicitly.");
                return Ok(1);
            }
        }
    }
    if !Path::new(&log_path).exists() {
        println!("No log file found at {log_path}");
        return Ok(1);
    }
    let mut cmd = Command::new("tail");
    cmd.arg("-n").arg(lines_raw);
    if follow {
        cmd.arg("-f");
    }
    cmd.arg(&log_path);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    match cmd.status() {
        Ok(status) => Ok(status.code().unwrap_or(0)),
        Err(err) => Err(TraceError::InvalidInput(format!(
            "Failed to run tail: {err}"
        ))),
    }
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

fn pad_left(s: &str, width: usize) -> String {
    if s.len() >= width {
        s.to_string()
    } else {
        format!("{}{s}", " ".repeat(width - s.len()))
    }
}

fn pct_ratio(n: f64) -> String {
    format!("{:.1}%", n * 100.0)
}

fn render_hook_stats(hook: &Value, window_label: &str, stats_path: &Path) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "=== Hook dispatch (last {window_label}, from {}) ===",
        short_path(stats_path)
    ));
    lines.push(format!("  total invocations: {}", hook["total"]));
    if hook["total"].as_i64().unwrap_or(0) == 0 {
        lines.push("  (no hook invocations recorded in this window)".to_string());
        return lines.join("\n");
    }
    let fmt = |label: &str, s: &Value| -> String {
        let count = s["count"].as_i64().unwrap_or(0);
        let share = s["share"].as_f64().unwrap_or(0.0);
        let p50 = s["p50"].as_f64().unwrap_or(0.0);
        let p95 = s["p95"].as_f64().unwrap_or(0.0);
        format!(
            "  {label}: {} ({}) p50={} p95={}",
            pad_left(&count.to_string(), 6),
            pad_left(&pct_ratio(share), 5),
            pad_left(&format!("{p50}ms"), 6),
            pad_left(&format!("{p95}ms"), 6)
        )
    };
    lines.push(fmt("daemon path  ", &hook["daemon"]));
    lines.push(fmt("cli fallback ", &hook["cli"]));
    lines.push(fmt("skipped      ", &hook["skipped"]));
    lines.push("  (durations are daemon round-trip; the hook does not wait on them)".to_string());
    if let Some(reasons) = hook["reasons"].as_object() {
        if !reasons.is_empty() {
            let mut keys: Vec<&String> = reasons.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| format!("\"{k}\": {}", reasons[*k]))
                .collect();
            lines.push(format!("  failure reasons: {{ {} }}", parts.join(", ")));
        }
    }
    lines.join("\n")
}

fn session_fallback_summary(paths: &Paths, window_ms: i64) -> Value {
    let now_ms = now_ms();
    let cutoff = if window_ms > 0 {
        Some(now_ms - window_ms)
    } else {
        None
    };
    let mut total = 0i64;
    let mut by_reason: Map<String, Value> = Map::new();
    let mut excluded: Map<String, Value> = Map::new();
    let mut oldest_ts = now_ms;
    if let Ok(text) = fs::read_to_string(&paths.session_fallbacks_path) {
        for raw in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(raw.trim()) else {
                continue;
            };
            let Some(ts) = value.get("ts").and_then(Value::as_f64) else {
                continue;
            };
            let ts = ts as i64;
            if ts < oldest_ts {
                oldest_ts = ts;
            }
            let Some(reason) = value.get("reason").and_then(Value::as_str) else {
                continue;
            };
            if let Some(cutoff) = cutoff {
                if ts < cutoff {
                    continue;
                }
            }
            let count = by_reason.get(reason).and_then(Value::as_i64).unwrap_or(0) + 1;
            by_reason.insert(reason.to_string(), Value::from(count));
            if reason == "proxy-send-transient" {
                let count = excluded.get(reason).and_then(Value::as_i64).unwrap_or(0) + 1;
                excluded.insert(reason.to_string(), Value::from(count));
            } else {
                total += 1;
            }
        }
    }
    let span_ms = if window_ms > 0 {
        window_ms
    } else {
        (now_ms - oldest_ts).max(1)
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

fn render_session_fallbacks(summary: &Value, window_label: &str) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "=== Session local-fallbacks (last {window_label}) ==="
    ));
    let total = summary["total"].as_i64().unwrap_or(0);
    let by_reason = summary["byReason"].as_object().cloned().unwrap_or_default();
    let transient = summary["excludedFromTotal"]
        .get("proxy-send-transient")
        .or_else(|| by_reason.get("proxy-send-transient"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if total == 0 && transient == 0 {
        lines.push("  (no local-mode fallbacks recorded in this window)".to_string());
        return lines.join("\n");
    }
    let per_min = summary["perMin"].as_f64().unwrap_or(0.0);
    lines.push(format!("  total: {total} ({per_min:.2}/min)"));
    if !by_reason.is_empty() {
        let mut keys: Vec<&String> = by_reason.keys().collect();
        keys.sort();
        let parts: Vec<String> = keys
            .iter()
            .map(|k| format!("\"{k}\": {}", by_reason[*k]))
            .collect();
        lines.push(format!("  by reason: {{ {} }}", parts.join(", ")));
    }
    if transient > 0 {
        lines.push(format!(
            "  (of which \"proxy-send-transient\": {transient} stayed on proxy — failed sends while /health answered, no local backend built)"
        ));
    }
    lines.join("\n")
}

fn render_daemon_events(stats: &Value) -> String {
    let mut lines = Vec::new();
    lines.push("=== Daemon reindex events (since startup, from journal) ===".to_string());
    let total = stats["total"].as_i64().unwrap_or(0);
    lines.push(format!("  total: {total}"));
    if total == 0 {
        lines.push("  (no reindex-file events recorded since daemon start)".to_string());
        return lines.join("\n");
    }
    let pct_of = |n: i64| format!("{:.1}%", (n as f64 / total as f64) * 100.0);
    let recent = stats["fast_skipped_recent"].as_i64().unwrap_or(0);
    let hash = stats["fast_skipped_hash"].as_i64().unwrap_or(0);
    let churn = stats["fast_skipped_churn"].as_i64().unwrap_or(0);
    let indexed = stats["indexed"].as_i64().unwrap_or(0);
    lines.push(format!(
        "  fast (skipped_recent): {recent} ({})",
        pct_of(recent)
    ));
    lines.push(format!(
        "  fast (skipped_hash):   {hash} ({})",
        pct_of(hash)
    ));
    if churn > 0 {
        lines.push(format!(
            "  fast (skipped_churn):  {churn} ({})",
            pct_of(churn)
        ));
    }
    lines.push(format!(
        "  indexed:               {indexed} ({})",
        pct_of(indexed)
    ));
    lines.push(format!(
        "  per-call: p50={}ms p95={}ms  queued p95={}ms",
        stats["p50_ms"].as_f64().unwrap_or(0.0),
        stats["p95_ms"].as_f64().unwrap_or(0.0),
        stats["p95_queued_ms"].as_f64().unwrap_or(0.0)
    ));
    lines.join("\n")
}

fn fetch_daemon_stats(port: u16) -> Option<Value> {
    let raw = http::get_json(port, "/api/stats", 2_000)?;
    let obj = raw.as_object()?;
    Some(json!({
        "total": obj.get("total").and_then(Value::as_i64).unwrap_or(0),
        "fast_skipped_recent": obj.get("fast_skipped_recent").and_then(Value::as_i64).unwrap_or(0),
        "fast_skipped_hash": obj.get("fast_skipped_hash").and_then(Value::as_i64).unwrap_or(0),
        "fast_skipped_churn": obj.get("fast_skipped_churn").and_then(Value::as_i64).unwrap_or(0),
        "indexed": obj.get("indexed").and_then(Value::as_i64).unwrap_or(0),
        "p50_ms": obj.get("p50_ms").and_then(Value::as_f64).unwrap_or(0.0),
        "p95_ms": obj.get("p95_ms").and_then(Value::as_f64).unwrap_or(0.0),
        "p95_queued_ms": obj.get("p95_queued_ms").and_then(Value::as_f64).unwrap_or(0.0),
    }))
}

pub fn run_stats(paths: &Paths, since: &str, json_output: bool, port_raw: &str) -> Result<i32> {
    let Some(since_ms) = parse_duration(since) else {
        eprintln!("Invalid --since value: {since}. Use forms like 1h, 24h, 7d.");
        return Ok(2);
    };
    let now = now_ms();
    let lines = read_hook_stats(&paths.hook_stats_path);
    let hook = aggregate_hook_stats(&lines, Some(now - since_ms), now);
    let port = parse_port(port_raw, paths.default_daemon_port);
    let daemon = fetch_daemon_stats(port);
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
    println!(
        "{}",
        render_hook_stats(&hook, since, &paths.hook_stats_path)
    );
    println!();
    println!("{}", render_session_fallbacks(&fallbacks, since));
    println!();
    if let Some(daemon) = &daemon {
        println!("{}", render_daemon_events(daemon));
    } else {
        println!(
            "=== Daemon reindex events (since startup) ===\n  daemon not reachable on port {port}; skip section."
        );
    }
    Ok(0)
}

pub fn run_start(paths: &Paths, port_raw: &str) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    if let Some(error) = lifecycle::daemon_management_error(paths, port) {
        eprintln!("Failed to start daemon: {error}");
        return Ok(1);
    }
    if health(port).is_some() {
        println!("Daemon is already running on port {port}.");
        return Ok(0);
    }
    if lifecycle::is_daemon_disabled(paths) {
        println!("Clearing daemon opt-out (set by a previous `daemon stop`).");
        lifecycle::enable_daemon(paths);
    }
    if !lifecycle::acquire_spawn_lock(paths) {
        if lifecycle::wait_for_daemon_up(port, 10_000) {
            println!("Daemon is already running on port {port} (started concurrently).");
            return Ok(0);
        }
        eprintln!("Another process is starting the daemon but it did not respond in time.");
        return Ok(1);
    }
    let outcome = (|| -> Result<i32> {
        if health(port).is_some() {
            println!("Daemon is already running on port {port}.");
            return Ok(0);
        }
        let result = lifecycle::ensure_daemon(paths, port);
        if !result.ok {
            eprintln!(
                "Failed to start daemon: {}",
                result.error.as_deref().unwrap_or("unknown")
            );
            return Ok(1);
        }
        if !lifecycle::wait_for_daemon_up(port, 10_000) {
            eprintln!("Daemon start issued but /health did not respond on port {port} within 10s.");
            eprintln!("Check logs: trace-mcp daemon logs");
            return Ok(1);
        }
        println!(
            "Daemon started on port {port} (strategy: {}).",
            result.strategy.unwrap_or("unknown")
        );
        Ok(0)
    })();
    lifecycle::release_spawn_lock(paths);
    let code = outcome?;
    if code == 0 {
        if cfg!(target_os = "macos") {
            println!("  Plist: {}", lifecycle::launchd_plist_path().display());
        }
        println!("  Logs:  {}", paths.daemon_log_path.display());
    }
    Ok(code)
}

pub fn run_stop(paths: &Paths) -> Result<i32> {
    let _ = ensure_global_dirs(paths);
    let swept = match lifecycle::stop_daemon(paths) {
        Ok(swept) => swept,
        Err(error) => {
            eprintln!("Failed to stop daemon: {error}");
            return Ok(1);
        }
    };
    if !swept.is_empty() {
        let pids: Vec<String> = swept.iter().map(ToString::to_string).collect();
        println!(
            "Daemon stopped ({} stray daemon(s) also terminated: {}).",
            swept.len(),
            pids.join(", ")
        );
    } else {
        println!("Daemon stopped.");
    }
    println!(
        "Auto-spawn is now disabled — stdio sessions will run local-only and will not reinstall the daemon. Re-enable with `trace-mcp daemon start`."
    );
    Ok(0)
}

pub fn run_restart(paths: &Paths, port_raw: &str, force: bool) -> Result<i32> {
    let port = parse_port(port_raw, paths.default_daemon_port);
    let restart_wait_ms = lifecycle::DAEMON_SHUTDOWN_DEADLINE_MS + 10_000;
    if !lifecycle::acquire_spawn_lock(paths) {
        if lifecycle::wait_for_daemon_up(port, restart_wait_ms) {
            println!(
                "Another process is (re)starting the daemon — it is now responding on port {port}."
            );
            return Ok(0);
        }
        eprintln!("Another process holds the daemon spawn lock but no daemon came up.");
        return Ok(1);
    }
    let result = lifecycle::restart_daemon(paths, port, force);
    lifecycle::release_spawn_lock(paths);
    if !result.ok {
        eprintln!(
            "Failed to restart daemon: {}",
            result.error.as_deref().unwrap_or("unknown")
        );
        return Ok(1);
    }
    if result.throttled {
        println!(
            "Daemon restart was throttled: daemon is alive and was recently restarted (use --force to override)."
        );
        return Ok(0);
    }
    if !lifecycle::wait_for_daemon_up(port, restart_wait_ms) {
        eprintln!(
            "Daemon restart issued but /health did not respond on port {port} within {}s.",
            restart_wait_ms / 1000
        );
        eprintln!("Check logs: trace-mcp daemon logs");
        return Ok(1);
    }
    println!(
        "Daemon restarted on port {port} (strategy: {}).",
        result.strategy.unwrap_or("unknown")
    );
    Ok(0)
}

/// Background loops (rotation, pid re-assert, vitals) with a shared stop flag.
struct LoopControl {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

/// Park the current thread until `interval` elapses or `stop` is set. Returns
/// true when stopped. `LoopControl::stop` unparks each thread so shutdown does
/// not wait out the full interval.
fn park_until_deadline(stop: &AtomicBool, interval: Duration) -> bool {
    let deadline = Instant::now() + interval;
    loop {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::park_timeout(deadline.saturating_duration_since(now));
    }
}

impl LoopControl {
    fn start(paths: Paths) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        // Log-size rotation loop (immediate check + every 60s).
        {
            let paths = paths.clone();
            let stop = Arc::clone(&stop);
            let handle = std::thread::Builder::new()
                .name("trace-log-rotate".into())
                .spawn(move || {
                    lifecycle::rotate_daemon_log_in_place(
                        &paths.daemon_log_path,
                        lifecycle::DAEMON_LOG_MAX_BYTES,
                    );
                    while !park_until_deadline(&stop, lifecycle::DAEMON_LOG_ROTATE_INTERVAL) {
                        lifecycle::rotate_daemon_log_in_place(
                            &paths.daemon_log_path,
                            lifecycle::DAEMON_LOG_MAX_BYTES,
                        );
                    }
                })
                .ok();
            if let Some(handle) = handle {
                handles.push(handle);
            }
        }

        // PID re-assert loop (TRA-525).
        {
            let paths = paths.clone();
            let stop = Arc::clone(&stop);
            let handle = std::thread::Builder::new()
                .name("trace-pid-reassert".into())
                .spawn(move || {
                    while !park_until_deadline(&stop, lifecycle::PID_REASSERT_INTERVAL) {
                        lifecycle::reassert_own_daemon_pid_file(&paths);
                    }
                })
                .ok();
            if let Some(handle) = handle {
                handles.push(handle);
            }
        }

        // Vitals loop (immediate + every 60s).
        {
            let paths = paths.clone();
            let stop = Arc::clone(&stop);
            let handle = std::thread::Builder::new()
                .name("trace-vitals".into())
                .spawn(move || {
                    let started = Instant::now();
                    diag::log_vitals(&paths, 0, 0, started.elapsed().as_secs() as i64);
                    const VITALS_INTERVAL: Duration = Duration::from_secs(60);
                    while !park_until_deadline(&stop, VITALS_INTERVAL) {
                        diag::log_vitals(&paths, 0, 0, started.elapsed().as_secs() as i64);
                    }
                })
                .ok();
            if let Some(handle) = handle {
                handles.push(handle);
            }
        }

        Self { stop, handles }
    }

    fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        for handle in &self.handles {
            handle.thread().unpark();
        }
        for handle in self.handles {
            let _ = handle.join();
        }
    }
}

fn is_signal_reason(reason: &str) -> bool {
    matches!(reason, "SIGTERM" | "SIGINT" | "SIGHUP")
}

/// Start the HTTP/SSE daemon and block until a signal triggers graceful
/// shutdown. Exit codes match the TS `serve-http` contract:
/// `0` graceful shutdown, `2` EADDRINUSE bind race, `1` bind-host refusal /
/// ephemeral install refusal / invalid port / other startup failure.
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
    let paths = Paths::resolve();
    let started = Instant::now();
    let uptime_sec = || started.elapsed().as_secs() as i64;
    // Install signal handlers before any lifecycle bookkeeping so an early
    // SIGTERM during startup is still a graceful shutdown, not a raw signal
    // death (the TS server wires handlers before listen for the same reason).
    trace_daemon::install_signal_handlers();

    // TRA-1807 + Multica task guard: fail closed before binding or claiming
    // daemon.pid.
    let entry = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let allow_ephemeral = std::env::var("TRACE_MCP_ALLOW_EPHEMERAL_DAEMON")
        .map(|v| v == "1")
        .unwrap_or(false);
    let refusal = lifecycle::multica_task_daemon_refusal(&entry, &cwd, allow_ephemeral)
        .or_else(|| lifecycle::ephemeral_serve_http_refusal(&entry, allow_ephemeral));
    if let Some(refusal) = refusal {
        eprintln!("{refusal}");
        diag::write_exit_breadcrumb(
            &paths,
            Some(1),
            Some("ephemeral-install-refusal"),
            uptime_sec(),
        );
        return Ok(1);
    }
    if let Some(preset) = &preset {
        std::env::set_var("TRACE_MCP_PRESET", preset);
    }
    let loops = LoopControl::start(paths.clone());
    lifecycle::log_previous_exit(&paths);

    let mut config = trace_daemon::DaemonConfig::new(paths.home.clone());
    let raw_config = super::config::load_global_config_raw(&paths);
    let env_worktree = std::env::var("TRACE_MCP_WORKTREE_INDEX").ok();
    config.worktree_index = trace_daemon::worktree_index::resolve_worktree_index_settings(
        raw_config.get("worktree_index"),
        env_worktree.as_deref(),
    );
    config.host = host.to_string();
    config.port = port;
    config.allow_remote = allow_remote;
    config.preset = preset;
    match trace_daemon::Daemon::start(config) {
        Ok(daemon) => {
            // TRA-525/TRA-421: we own the port, so only now claim daemon.pid
            // with an identity token. trace-daemon already wrote a token-less
            // (macOS) registration; rewrite it with the captured token.
            lifecycle::write_own_daemon_pid_file(&paths);
            let pid = std::process::id() as i64;
            let was_unclean = diag::record_daemon_start(&paths, pid, now_ms());
            if was_unclean {
                let counters = diag::read_daemon_reliability_counters(&paths);
                let stall_summary = diag::summarize_stall_alerts(&diag::read_recent_stall_alerts(
                    &diag::stall_alerts_path(&paths),
                    10,
                ));
                let previous_pid = counters
                    .previous_pid
                    .or_else(|| stall_summary.unrecovered_fatal.as_ref().and_then(|a| a.pid));
                let previous_started_at = counters.previous_started_at;
                let oom = diag::read_recent_oom_crashes_with_diagnostics(diag::OomReadOptions {
                    target_pid: previous_pid,
                    since_ms: previous_started_at,
                    ..Default::default()
                });
                let launchd_exit = lifecycle::get_launchd_last_exit();
                diag::log_unclean_stop_diagnosis(
                    &paths,
                    &counters,
                    launchd_exit.as_ref(),
                    &stall_summary,
                    oom.matched.first(),
                    oom.rejected.first(),
                    previous_pid,
                    previous_started_at,
                );
            }

            let reason = daemon.wait_for_shutdown();
            let mut record = Map::new();
            record.insert("level".to_string(), json!(30));
            record.insert("time".to_string(), json!(now_ms()));
            record.insert("pid".to_string(), json!(std::process::id()));
            record.insert("name".to_string(), json!("trace-mcp"));
            record.insert("reason".to_string(), json!(reason));
            record.insert("uptimeSec".to_string(), json!(uptime_sec()));
            record.insert("projectsLoaded".to_string(), json!(0));
            record.insert("reindexInFlight".to_string(), json!(0));
            if is_signal_reason(reason) {
                for (key, value) in lifecycle::describe_stop_context(&paths) {
                    record.insert(key, value);
                }
            }
            record.insert("msg".to_string(), json!("Daemon shutting down"));
            let line = serde_json::to_string(&Value::Object(record)).unwrap_or_default();
            if let Ok(mut file) = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&paths.daemon_log_path)
            {
                use std::io::Write;
                let _ = file.write_all(format!("{line}\n").as_bytes());
            }
            let shutdown_started = Instant::now();
            loops.stop();
            daemon.shutdown(reason);
            lifecycle::clear_own_daemon_pid_file(&paths);
            diag::record_daemon_clean_stop(&paths);
            lifecycle::append_daemon_log(
                &paths,
                "Daemon shutdown complete",
                &[(
                    "elapsedMs",
                    json!(shutdown_started.elapsed().as_millis() as i64),
                )],
            );
            diag::write_exit_breadcrumb(&paths, Some(0), Some(reason), uptime_sec());
            drop(daemon);
            Ok(0)
        }
        Err(err) => match err {
            trace_daemon::DaemonError::BindAddrInUse(_) => {
                eprintln!("error: {err}");
                diag::write_exit_breadcrumb(
                    &paths,
                    Some(2),
                    Some("eaddrinuse-bind-race"),
                    uptime_sec(),
                );
                loops.stop();
                Ok(2)
            }
            trace_daemon::DaemonError::BindRefused(_) => {
                eprintln!("{err}");
                diag::write_exit_breadcrumb(
                    &paths,
                    Some(1),
                    Some("invalid-bind-host"),
                    uptime_sec(),
                );
                loops.stop();
                Ok(1)
            }
            other => {
                loops.stop();
                Err(TraceError::InvalidInput(other.to_string()))
            }
        },
    }
}

/// Doctor/status helper re-exported for other modules.
pub fn read_registered_daemon_pid(paths: &Paths) -> Option<i64> {
    lifecycle::read_registered_daemon_pid(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    #[test]
    fn duration_parser_matches_ts() {
        assert_eq!(parse_duration("1h"), Some(3_600_000));
        assert_eq!(parse_duration("30s"), Some(30_000));
        assert_eq!(parse_duration("7d"), Some(604_800_000));
        assert_eq!(parse_duration("15"), Some(15 * 3_600_000));
        assert_eq!(parse_duration("0h"), None);
        assert_eq!(parse_duration("abc"), None);
        assert_eq!(parse_duration("1w"), None);
    }

    #[test]
    fn stats_rendering_matches_contract() {
        let tmp = TempDir::new("stats-render");
        let paths_home = trace_core::normalize_abs(tmp.path());
        let hook_path = paths_home.join("hook-stats.jsonl");
        let now = now_ms();
        let lines = vec![
            (now - 1000, "daemon".to_string(), "ok".to_string(), 12.0),
            (now - 2000, "cli".to_string(), "timeout".to_string(), 400.0),
        ];
        let hook = aggregate_hook_stats(&lines, Some(now - 3_600_000), now);
        let rendered = render_hook_stats(&hook, "1h", &hook_path);
        assert!(rendered.contains("=== Hook dispatch (last 1h, from "));
        assert!(rendered.contains("  total invocations: 2"));
        assert!(rendered.contains("daemon path  "));
        assert!(
            rendered.contains("(durations are daemon round-trip; the hook does not wait on them)")
        );
        assert!(rendered.contains("  failure reasons: { \"timeout\": 1 }"));
    }

    #[test]
    fn session_fallbacks_exclude_transient_from_total() {
        let tmp = TempDir::new("fallback-summary");
        let home = trace_core::normalize_abs(tmp.path());
        let mut paths = Paths::resolve();
        paths.home = home.clone();
        paths.session_fallbacks_path = home.join("session-fallbacks.jsonl");
        let now = now_ms();
        let body = format!(
            "{}\n{}\n{}\n",
            json!({"ts": now - 5000, "reason": "proxy-initialize-timeout", "pid": 1}),
            json!({"ts": now - 4000, "reason": "proxy-send-transient", "pid": 2}),
            json!({"ts": now - 100000, "reason": "daemon-disappeared", "pid": 3})
        );
        fs::write(&paths.session_fallbacks_path, body).unwrap();
        let summary = session_fallback_summary(&paths, 60_000);
        assert_eq!(summary["total"], 1);
        assert_eq!(summary["excludedFromTotal"]["proxy-send-transient"], 1);
        let rendered = render_session_fallbacks(&summary, "1h");
        assert!(rendered.contains("total: 1 ("));
        assert!(rendered.contains(
            "by reason: { \"proxy-initialize-timeout\": 1, \"proxy-send-transient\": 1 }"
        ));
        assert!(rendered.contains("stayed on proxy"));
    }
}
