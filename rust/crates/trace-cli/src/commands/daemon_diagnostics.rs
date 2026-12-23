// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon diagnostics mirroring `src/daemon/unclean-stop.ts`,
//! `src/daemon/exit-breadcrumb.ts`, `src/daemon/vitals-log.ts`,
//! `src/daemon/version-drift.ts` and the daemon reliability counters in
//! `src/telemetry/usage-ping.ts`.

#![allow(dead_code)]

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use super::paths::{format_iso_ms, now_iso8601, Paths};

pub const STALL_ALERTS_FILENAME: &str = "stall-alerts.jsonl";
pub const DAEMON_COALITION_NAME: &str = "com.trace-mcp.server";
const MAX_IPS_BYTES: u64 = 512 * 1024;
const MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ── Stall watchdog alerts (TRA-2037) ────────────────────────────────────

pub fn stall_alerts_path(paths: &Paths) -> PathBuf {
    paths.index_dir.join(STALL_ALERTS_FILENAME)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StallAlert {
    pub time: Option<String>,
    pub pid: Option<i64>,
    pub kind: Option<String>,
    pub stall_ms: Option<f64>,
}

/// Tail of the watchdog alert file: most recent `max_lines` parseable
/// entries, oldest first.
pub fn read_recent_stall_alerts(alert_file: &Path, max_lines: usize) -> Vec<StallAlert> {
    let Ok(text) = fs::read_to_string(alert_file) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(obj) = value.as_object() else {
            continue;
        };
        let mut alert = StallAlert::default();
        if let Some(time) = obj.get("time").and_then(Value::as_str) {
            alert.time = Some(time.to_string());
        }
        if let Some(pid) = obj.get("pid").and_then(Value::as_i64) {
            alert.pid = Some(pid);
        }
        if let Some(kind) = obj.get("kind").and_then(Value::as_str) {
            alert.kind = Some(kind.to_string());
        }
        if let Some(stall_ms) = obj.get("stallMs").and_then(Value::as_f64) {
            alert.stall_ms = Some(stall_ms);
        }
        out.push(alert);
    }
    let keep = max_lines.max(1);
    if out.len() > keep {
        out.split_off(out.len() - keep)
    } else {
        out
    }
}

#[derive(Debug, Clone, Default)]
pub struct StallAlertSummary {
    pub count: usize,
    pub last_fatal: Option<StallAlert>,
    pub last_stalled: Option<StallAlert>,
    pub last_recovered: Option<StallAlert>,
    pub unrecovered_fatal: Option<StallAlert>,
}

/// Reduce a tail to the latest entry per kind + the unrecovered-fatal verdict.
pub fn summarize_stall_alerts(alerts: &[StallAlert]) -> StallAlertSummary {
    let mut summary = StallAlertSummary {
        count: alerts.len(),
        ..Default::default()
    };
    for alert in alerts {
        match alert.kind.as_deref() {
            Some("fatal") => summary.last_fatal = Some(alert.clone()),
            Some("stalled") => summary.last_stalled = Some(alert.clone()),
            Some("recovered") => summary.last_recovered = Some(alert.clone()),
            _ => {}
        }
    }
    if let Some(fatal) = &summary.last_fatal {
        if let Some(fatal_idx) = alerts
            .iter()
            .rposition(|a| a.kind.as_deref() == Some("fatal"))
        {
            let recovered_after = alerts[fatal_idx + 1..]
                .iter()
                .any(|a| a.kind.as_deref() == Some("recovered"));
            if !recovered_after {
                summary.unrecovered_fatal = Some(fatal.clone());
            }
        }
    }
    summary
}

fn format_alert(alert: &StallAlert) -> String {
    let mut parts = vec![alert.time.clone().unwrap_or_else(|| "?".to_string())];
    if let Some(pid) = alert.pid {
        parts.push(format!("pid {pid}"));
    }
    let stall = match alert.stall_ms {
        Some(ms) if ms.fract() == 0.0 => format!("{}ms", ms as i64),
        Some(ms) => format!("{ms}ms"),
        None => "?ms".to_string(),
    };
    parts.push(format!("stall {stall}"));
    parts.join(", ")
}

/// Human-readable lines for `daemon status` (`[]` when quiet).
pub fn format_stall_alerts(summary: &StallAlertSummary) -> Vec<String> {
    if summary.count == 0 {
        return Vec::new();
    }
    if let Some(fatal) = &summary.unrecovered_fatal {
        vec![format!(
            "  Stall watchdog: previous run SIGKILLed after a hard stall ({})",
            format_alert(fatal)
        )]
    } else if let Some(fatal) = &summary.last_fatal {
        vec![format!(
            "  Stall watchdog: last fatal stall recovered since ({})",
            format_alert(fatal)
        )]
    } else if let Some(stalled) = &summary.last_stalled {
        vec![format!(
            "  Stall watchdog: last stall (recovered): {}",
            format_alert(stalled)
        )]
    } else {
        Vec::new()
    }
}

/// Human-readable line for `daemon status` (`[]` when quiet).
pub fn format_stall_summary(summary: &StallAlertSummary) -> Vec<String> {
    format_stall_alerts(summary)
}

// ── V8 heap OOM crash reports (TRA-2056 / TRA-2443) ─────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OomCrashReport {
    pub path: PathBuf,
    pub mtime_ms: i64,
    pub pid: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct OomCrashesWithDiagnostics {
    pub matched: Vec<OomCrashReport>,
    pub rejected: Vec<(OomCrashReport, String)>,
}

pub fn oom_crash_report_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    Some(
        super::paths::raw_home_dir()
            .join("Library")
            .join("Logs")
            .join("DiagnosticReports"),
    )
}

fn file_mtime(path: &Path) -> Option<i64> {
    let meta = fs::metadata(path).ok()?;
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

#[derive(Debug, Clone)]
pub struct OomReadOptions {
    pub dir_override: Option<PathBuf>,
    pub max_reports: usize,
    pub target_pid: Option<i64>,
    pub since_ms: Option<i64>,
    pub max_age_ms: Option<i64>,
    pub now_ms: Option<i64>,
}

impl Default for OomReadOptions {
    fn default() -> Self {
        Self {
            dir_override: None,
            max_reports: 3,
            target_pid: None,
            since_ms: None,
            max_age_ms: None,
            now_ms: None,
        }
    }
}

pub fn evaluate_oom_crash_freshness(
    report: &OomCrashReport,
    target_pid: Option<i64>,
    since_ms: Option<i64>,
    max_age_ms: Option<i64>,
    now_ms: i64,
) -> (bool, String) {
    if let (Some(target), Some(pid)) = (target_pid, report.pid) {
        if pid != target {
            return (
                false,
                format!("PID mismatch (report pid {pid} != target pid {target})"),
            );
        }
    }
    if let Some(since) = since_ms {
        if report.mtime_ms < since {
            let diff_sec = (since - report.mtime_ms + 500) / 1000;
            return (
                false,
                format!("stale: report mtime predates daemon run start by {diff_sec}s"),
            );
        }
    }
    let max_age = max_age_ms.or_else(|| {
        if since_ms.is_some() || target_pid.is_some() {
            None
        } else {
            Some(MAX_AGE_MS)
        }
    });
    if let Some(max_age) = max_age {
        if now_ms - report.mtime_ms > max_age {
            let age_hours = ((now_ms - report.mtime_ms) as f64 / 3_600_000.0).round() as i64;
            let max_hours = (max_age as f64 / 3_600_000.0).round() as i64;
            return (
                false,
                format!("stale: report is {age_hours}h old (exceeds max age of {max_hours}h)"),
            );
        }
    }
    (
        true,
        "matched target PID and recent time window".to_string(),
    )
}

/// Scan for V8 heap-OOM crash reports with match diagnostics.
pub fn read_recent_oom_crashes_with_diagnostics(opts: OomReadOptions) -> OomCrashesWithDiagnostics {
    let dir = opts.dir_override.or_else(oom_crash_report_dir);
    let Some(dir) = dir else {
        return OomCrashesWithDiagnostics::default();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return OomCrashesWithDiagnostics::default();
    };
    let mut with_mtime: Vec<(PathBuf, i64)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !(name.starts_with("node-") && name.ends_with(".ips")) {
            continue;
        }
        if let Some(mtime_ms) = file_mtime(&path) {
            with_mtime.push((path, mtime_ms));
        }
    }
    with_mtime.sort_by_key(|a| std::cmp::Reverse(a.1));

    let now = opts.now_ms.unwrap_or_else(now_ms);
    let max_reports = opts.max_reports.max(1);
    let mut matched = Vec::new();
    let mut rejected = Vec::new();

    for (path, mtime_ms) in with_mtime.into_iter().take(20) {
        if matched.len() >= max_reports {
            break;
        }
        let Ok(mut file) = File::open(&path) else {
            continue;
        };
        let mut buf = Vec::new();
        let mut limited = Vec::new();
        if file.read_to_end(&mut buf).is_err() {
            continue;
        }
        let len = buf.len().min(MAX_IPS_BYTES as usize);
        limited.extend_from_slice(&buf[..len]);
        let text = String::from_utf8_lossy(&limited);
        if !text.contains(DAEMON_COALITION_NAME) {
            continue;
        }
        if !text.contains("FatalProcessOutOfMemory") && !text.contains("OOMErrorHandler") {
            continue;
        }
        let pid = parse_report_pid(&text);
        let report = OomCrashReport {
            path,
            mtime_ms,
            pid,
        };
        let (fresh, reason) = evaluate_oom_crash_freshness(
            &report,
            opts.target_pid,
            opts.since_ms,
            opts.max_age_ms,
            now,
        );
        if fresh {
            matched.push(report);
        } else {
            rejected.push((report, reason));
        }
    }
    OomCrashesWithDiagnostics { matched, rejected }
}

fn parse_report_pid(text: &str) -> Option<i64> {
    let idx = text.find("\"pid\"")?;
    let rest = &text[idx + "\"pid\"".len()..];
    let colon = rest.find(':')?;
    let value = rest[colon + 1..].trim_start();
    let digits: String = value.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok()
}

/// Human-readable lines for `daemon status` (`[]` when no match).
pub fn format_oom_crashes(reports: &[OomCrashReport]) -> Vec<String> {
    let Some(latest) = reports.first() else {
        return Vec::new();
    };
    let when = format_iso_ms(latest.mtime_ms);
    let pid = latest
        .pid
        .map(|pid| format!(", pid {pid}"))
        .unwrap_or_default();
    vec![format!(
        "  V8 heap OOM crash report: {} ({when}{pid})",
        latest.path.display()
    )]
}

// ── Daemon reliability telemetry counters (TRA-671) ─────────────────────

fn telemetry_state_path(paths: &Paths) -> PathBuf {
    paths.home.join("telemetry-state.json")
}

fn is_telemetry_disabled(paths: &Paths) -> bool {
    if let Ok(value) = std::env::var("TRACE_MCP_TELEMETRY") {
        let lower = value.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "off" | "0" | "false") {
            return true;
        }
    }
    if let Ok(ci) = std::env::var("CI") {
        if ci == "true" || ci == "1" {
            return true;
        }
    }
    if let Ok(raw) = fs::read_to_string(&paths.global_config_path) {
        let stripped: String = raw
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        if let Ok(value) = serde_json::from_str::<Value>(&stripped) {
            if value
                .pointer("/telemetry/usage_ping")
                .and_then(Value::as_bool)
                == Some(false)
            {
                return true;
            }
        }
    }
    false
}

fn load_telemetry_state(paths: &Paths) -> Map<String, Value> {
    if let Ok(raw) = fs::read_to_string(telemetry_state_path(paths)) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            if map
                .get("installId")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false)
            {
                return map;
            }
        }
    }
    let mut map = Map::new();
    map.insert("installId".to_string(), json!(trace_daemon::uuid_v4()));
    map
}

fn save_telemetry_state(paths: &Paths, state: &Map<String, Value>) {
    let target = telemetry_state_path(paths);
    if let Some(parent) = target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&Value::Object(state.clone())) {
        let _ = fs::write(target, text);
    }
}

#[derive(Debug, Clone, Default)]
pub struct DaemonReliabilityCounters {
    pub starts: i64,
    pub unclean_stops: i64,
    pub previous_pid: Option<i64>,
    pub previous_started_at: Option<i64>,
}

/// Record one daemon start; returns true when the previous run died uncleanly.
pub fn record_daemon_start(paths: &Paths, pid: i64, now: i64) -> bool {
    if is_telemetry_disabled(paths) {
        return false;
    }
    let mut state = load_telemetry_state(paths);
    let was_unclean = state.get("daemonRunning").and_then(Value::as_bool) == Some(true);
    let previous_pid = if was_unclean {
        state.get("daemonPid").cloned()
    } else {
        None
    };
    let previous_started_at = if was_unclean {
        state.get("daemonStartedAt").cloned()
    } else {
        None
    };
    let starts = state
        .get("daemonStarts")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        + 1;
    let unclean = state
        .get("daemonUncleanStops")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        + i64::from(was_unclean);
    state.insert("daemonStarts".to_string(), json!(starts));
    state.insert("daemonUncleanStops".to_string(), json!(unclean));
    state.insert("daemonRunning".to_string(), json!(true));
    state.insert("daemonPid".to_string(), json!(pid));
    state.insert("daemonStartedAt".to_string(), json!(now));
    match previous_pid {
        Some(value) => {
            state.insert("previousDaemonPid".to_string(), value);
        }
        None => {
            state.remove("previousDaemonPid");
        }
    }
    match previous_started_at {
        Some(value) => {
            state.insert("previousDaemonStartedAt".to_string(), value);
        }
        None => {
            state.remove("previousDaemonStartedAt");
        }
    }
    save_telemetry_state(paths, &state);
    was_unclean
}

/// Read the daemon reliability counters (best-effort).
pub fn read_daemon_reliability_counters(paths: &Paths) -> DaemonReliabilityCounters {
    if is_telemetry_disabled(paths) {
        return DaemonReliabilityCounters::default();
    }
    let state = load_telemetry_state(paths);
    DaemonReliabilityCounters {
        starts: state
            .get("daemonStarts")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        unclean_stops: state
            .get("daemonUncleanStops")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        previous_pid: state.get("previousDaemonPid").and_then(Value::as_i64),
        previous_started_at: state.get("previousDaemonStartedAt").and_then(Value::as_i64),
    }
}

/// Mark the daemon as cleanly stopped (called from the shutdown handler).
pub fn record_daemon_clean_stop(paths: &Paths) {
    if is_telemetry_disabled(paths) {
        return;
    }
    let mut state = load_telemetry_state(paths);
    if state.get("daemonRunning").and_then(Value::as_bool) != Some(true) {
        return;
    }
    state.insert("daemonRunning".to_string(), json!(false));
    for key in [
        "daemonPid",
        "daemonStartedAt",
        "previousDaemonPid",
        "previousDaemonStartedAt",
    ] {
        state.remove(key);
    }
    save_telemetry_state(paths, &state);
}

/// Log one warn with everything knowable about the previous unclean death.
#[allow(clippy::too_many_arguments)]
pub fn log_unclean_stop_diagnosis(
    paths: &Paths,
    counters: &DaemonReliabilityCounters,
    launchd_exit: Option<&super::daemon_lifecycle::LaunchdLastExit>,
    stall_summary: &StallAlertSummary,
    oom_crash: Option<&OomCrashReport>,
    stale_oom_crash: Option<&(OomCrashReport, String)>,
    target_pid: Option<i64>,
    previous_started_at: Option<i64>,
) {
    let mut fields: Vec<(&str, Value)> = vec![
        ("daemonStarts", json!(counters.starts)),
        ("daemonUncleanStops", json!(counters.unclean_stops)),
        (
            "stallAlertFile",
            json!(stall_alerts_path(paths).to_string_lossy()),
        ),
        ("stallAlertsSeen", json!(stall_summary.count)),
    ];
    if let Some(pid) = target_pid {
        fields.push(("targetPid", json!(pid)));
    }
    if let Some(started) = previous_started_at {
        fields.push(("previousStartedAt", json!(started)));
    }
    if let Some(oom) = oom_crash {
        fields.push(("oomCrashReport", json!(oom.path.to_string_lossy())));
        if let Some(pid) = oom.pid {
            fields.push(("oomCrashPid", json!(pid)));
        }
    }
    if let Some((report, reason)) = stale_oom_crash {
        fields.push(("unmatchedOomReport", json!(report.path.to_string_lossy())));
        fields.push(("unmatchedOomReason", json!(reason)));
    }
    if let Some(info) = launchd_exit {
        if let Some(code) = info.exit_code {
            fields.push(("launchdLastExit", json!(code)));
        }
        if let Some(reason) = &info.reason {
            fields.push(("launchdLastExitReason", json!(reason)));
        }
        if let Some(runs) = info.runs {
            fields.push(("launchdRuns", json!(runs)));
        }
    }
    if let Some(fatal) = &stall_summary.unrecovered_fatal {
        fields.push((
            "watchdogFatal",
            json!({
                "time": fatal.time,
                "pid": fatal.pid,
                "kind": fatal.kind,
                "stallMs": fatal.stall_ms,
            }),
        ));
        fields.push((
            "likelyCause",
            json!("stall-watchdog SIGKILL after fatalAfterMs without an event-loop beat"),
        ));
        if let Some(oom) = oom_crash {
            fields.push(("correlatedOomCrash", json!(oom.path.to_string_lossy())));
        }
    } else if let Some(oom) = oom_crash {
        fields.push(("likelyCause", json!("V8 JavaScript heap OOM (FatalProcessOutOfMemory in the crash report; see daemon.log Daemon vitals heap_used_mb trajectory before the gap)")));
        let _ = oom;
    } else {
        if let Some(fatal) = &stall_summary.last_fatal {
            fields.push(("lastFatalStall", json!(fatal.time)));
        }
        if let Some(stalled) = &stall_summary.last_stalled {
            fields.push(("lastStall", json!(stalled.time)));
        }
        if launchd_exit.and_then(|i| i.exit_code) == Some(9) {
            fields.push(("likelyCause", json!("SIGKILL with no watchdog fatal — OS memory kill (Jetsam/OOM) or external kill -9; see daemon.log vitals trajectory before the gap")));
        }
    }
    super::daemon_lifecycle::append_daemon_log(
        paths,
        "Previous daemon run ended without a clean shutdown — last-will diagnosis (TRA-2037)",
        &fields,
    );
}

// ── Exit breadcrumb + vitals (TRA-1911 / TRA-267) ───────────────────────

pub fn rss_mb() -> i64 {
    #[cfg(unix)]
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let maxrss = usage.ru_maxrss as i64;
            #[cfg(target_os = "macos")]
            let bytes = maxrss;
            #[cfg(not(target_os = "macos"))]
            let bytes = maxrss * 1024;
            return ((bytes + 524_288) / 1_048_576).max(0);
        }
    }
    0
}

/// Append one synchronous exit breadcrumb to `daemon.log`.
pub fn write_exit_breadcrumb(
    paths: &Paths,
    exit_code: Option<i32>,
    shutdown_reason: Option<&str>,
    uptime_sec: i64,
) {
    let mut record = Map::new();
    record.insert("level".to_string(), json!(30));
    record.insert("time".to_string(), json!(now_ms()));
    record.insert("pid".to_string(), json!(std::process::id()));
    record.insert("name".to_string(), json!("trace-mcp"));
    record.insert(
        "exitCode".to_string(),
        exit_code.map(Value::from).unwrap_or(Value::Null),
    );
    record.insert(
        "shutdownReason".to_string(),
        shutdown_reason.map(Value::from).unwrap_or(Value::Null),
    );
    record.insert("uptimeSec".to_string(), json!(uptime_sec));
    record.insert("rssMb".to_string(), json!(rss_mb()));
    record.insert("msg".to_string(), json!("Daemon exit (sync breadcrumb)"));
    append_json_line(&paths.daemon_log_path, &Value::Object(record));
}

fn append_json_line(path: &Path, value: &Value) {
    let Ok(line) = serde_json::to_string(value) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// Log one vitals line (`Daemon vitals`) to `daemon.log`.
pub fn log_vitals(paths: &Paths, projects_loaded: i64, projects_indexing: i64, uptime_s: i64) {
    let rss = rss_mb();
    let mut record = Map::new();
    record.insert("level".to_string(), json!(30));
    record.insert("time".to_string(), json!(now_ms()));
    record.insert("pid".to_string(), json!(std::process::id()));
    record.insert("name".to_string(), json!("trace-mcp"));
    record.insert("rss_mb".to_string(), json!(rss));
    record.insert("heap_used_mb".to_string(), json!(rss));
    record.insert("heap_total_mb".to_string(), json!(rss));
    record.insert("external_mb".to_string(), json!(0));
    record.insert("uptime_s".to_string(), json!(uptime_s));
    record.insert("projects_loaded".to_string(), json!(projects_loaded));
    record.insert("projects_indexing".to_string(), json!(projects_indexing));
    record.insert("msg".to_string(), json!("Daemon vitals"));
    append_json_line(&paths.daemon_log_path, &Value::Object(record));
}

// ── Version drift (TRA-2721) ────────────────────────────────────────────

fn compare_versions(a: &str, b: &str) -> i32 {
    fn parse(v: &str) -> [i64; 3] {
        let cleaned: String = {
            let mut s = v.trim_start_matches(|c: char| !c.is_ascii_digit());
            if s.is_empty() {
                s = v;
            }
            s.chars()
                .filter(|c| c.is_ascii_digit() || *c == '.')
                .collect()
        };
        let mut out = [0i64; 3];
        for (idx, part) in cleaned.split('.').take(3).enumerate() {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            out[idx] = digits.parse::<i64>().unwrap_or(0);
        }
        out
    }
    let pa = parse(a);
    let pb = parse(b);
    for i in 0..3 {
        if pa[i] != pb[i] {
            return if pa[i] > pb[i] { 1 } else { -1 };
        }
    }
    0
}

pub const CURRENT_CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Default)]
pub struct VersionDriftReport {
    pub drift: bool,
    pub status: &'static str,
    pub warning: Option<String>,
    pub remedy: Option<String>,
}

/// Compare executing CLI, running daemon and launcher shim versions.
pub fn check_cli_daemon_version_drift(
    cli_version: &str,
    daemon_version: Option<&str>,
    launcher_version: Option<&str>,
    daemon_running: bool,
) -> VersionDriftReport {
    if cli_version == "0.0.0-dev" {
        return VersionDriftReport {
            drift: false,
            status: "dev_build",
            ..Default::default()
        };
    }
    let Some(daemon_version) = daemon_version.filter(|_| daemon_running) else {
        return VersionDriftReport {
            drift: false,
            status: "daemon_offline",
            ..Default::default()
        };
    };
    let cmp = compare_versions(cli_version, daemon_version);
    if cmp < 0 {
        return VersionDriftReport {
            drift: true,
            status: "cli_older",
            warning: Some(format!(
                "CLI version ({cli_version}) is older than the running daemon ({daemon_version}). Commands executed via shell PATH are using an outdated binary."
            )),
            remedy: Some(
                "Update the global package in your active PATH ('npm i -g trace-mcp@latest') or invoke commands via the control plane shim ('~/.trace/bin/trace')."
                    .to_string(),
            ),
        };
    }
    if cmp > 0 {
        return VersionDriftReport {
            drift: true,
            status: "cli_newer",
            warning: Some(format!(
                "CLI version ({cli_version}) is newer than the running daemon ({daemon_version}). The running daemon was started with an older version."
            )),
            remedy: Some(
                "Restart the daemon with 'trace-mcp daemon restart' to apply the updated code."
                    .to_string(),
            ),
        };
    }
    if let Some(launcher) = launcher_version {
        if compare_versions(cli_version, launcher) < 0 {
            return VersionDriftReport {
                drift: true,
                status: "cli_older",
                warning: Some(format!(
                    "CLI and daemon ({cli_version}) are older than the control plane launcher ({launcher})."
                )),
                remedy: Some(
                    "Update global CLI ('npm i -g trace-mcp@latest') or re-run 'trace-mcp init' to synchronize."
                        .to_string(),
                ),
            };
        }
        if compare_versions(cli_version, launcher) > 0 {
            return VersionDriftReport {
                drift: true,
                status: "cli_newer",
                warning: Some(format!(
                    "Control plane launcher ({launcher}) is older than CLI and daemon ({cli_version})."
                )),
                remedy: Some(
                    "Re-run 'trace-mcp init' to synchronize the launcher configuration.".to_string(),
                ),
            };
        }
    }
    VersionDriftReport {
        drift: false,
        status: "in_sync",
        ..Default::default()
    }
}

// ── Startup runtime integrity (TRA-1807) ────────────────────────────────

/// Verify the files `serve-http` needs next to the running JS entry.
pub fn check_daemon_runtime_intact(cli_dir: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let worker = cli_dir.join("extract-worker.js");
    if !worker.exists() {
        problems.push(format!(
            "extract worker entry missing: {} — the extract pool cannot start; reinstall trace-mcp from a stable location, then restart the daemon (TRA-1807)",
            worker.display()
        ));
    }
    let wasm = cli_dir.join("tree-sitter-wasm");
    if !wasm.exists() {
        problems.push(format!(
            "tree-sitter WASM grammar directory missing: {} — every parse will fail with ENOENT; reinstall trace-mcp from a stable location, then restart the daemon (TRA-1807)",
            wasm.display()
        ));
    }
    problems
}

/// Human-readable ISO timestamp for diagnostics.
pub fn timestamp_now() -> String {
    now_iso8601()
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    fn paths_for(tmp: &TempDir) -> Paths {
        let home = trace_core::normalize_abs(tmp.path());
        let mut paths = Paths::resolve();
        paths.home = home.clone();
        paths.index_dir = home.join("index");
        paths.daemon_log_path = home.join("daemon.log");
        paths.daemon_pid_path = home.join("daemon.pid");
        paths.daemon_disabled_path = home.join("daemon.disabled");
        paths.restart_marker_path = home.join("daemon-restart.marker");
        paths.global_config_path = home.join(".config.json");
        paths
    }

    #[test]
    fn stall_alerts_tail_summarize_and_format() {
        let tmp = TempDir::new("stall-alerts");
        let file = tmp.path().join("stall-alerts.jsonl");
        let lines = [
            json!({"time":"2026-01-01T00:00:00.000Z","pid":11,"kind":"stalled","stallMs":12000}),
            json!({"time":"2026-01-01T00:01:00.000Z","pid":11,"kind":"recovered","stallMs":15000}),
            json!({"time":"2026-01-01T00:02:00.000Z","pid":12,"kind":"fatal","stallMs":180000}),
        ];
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&file, &body).unwrap();
        let alerts = read_recent_stall_alerts(&file, 10);
        assert_eq!(alerts.len(), 3);
        let summary = summarize_stall_alerts(&alerts);
        assert_eq!(summary.count, 3);
        assert!(summary.unrecovered_fatal.is_some());
        let formatted = format_stall_alerts(&summary);
        assert_eq!(formatted.len(), 1);
        assert!(formatted[0].contains("previous run SIGKILLed after a hard stall"));
        assert!(formatted[0].contains("pid 12"));
        assert!(formatted[0].contains("stall 180000ms"));

        // Recovered after fatal -> not unrecovered.
        let recovered = vec![
            StallAlert {
                kind: Some("fatal".into()),
                time: Some("t1".into()),
                ..Default::default()
            },
            StallAlert {
                kind: Some("recovered".into()),
                time: Some("t2".into()),
                ..Default::default()
            },
        ];
        let summary = summarize_stall_alerts(&recovered);
        assert!(summary.unrecovered_fatal.is_none());
        assert!(format_stall_alerts(&summary)[0].contains("recovered since"));

        // Tail slicing keeps the most recent N.
        let last = read_recent_stall_alerts(&file, 1);
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].kind.as_deref(), Some("fatal"));

        // Empty tail is quiet.
        assert!(format_stall_alerts(&summarize_stall_alerts(&[])).is_empty());
    }

    #[test]
    fn oom_reports_match_coalition_oom_and_freshness() {
        let tmp = TempDir::new("oom-reports");
        let dir = tmp.path().join("DiagnosticReports");
        fs::create_dir_all(&dir).unwrap();
        let good = dir.join("node-2026-01-01-123.ips");
        fs::write(
            &good,
            r#"{"pid":4242,"coalitionName":"com.trace-mcp.server","exceptionReason":"FatalProcessOutOfMemory"}"#,
        )
        .unwrap();
        let other = dir.join("node-2026-01-01-999.ips");
        fs::write(&other, r#"{"pid":1,"other":"nothing"}"#).unwrap();

        let now = file_mtime(&good).unwrap() + 1000;
        let result = read_recent_oom_crashes_with_diagnostics(OomReadOptions {
            dir_override: Some(dir.clone()),
            now_ms: Some(now),
            ..Default::default()
        });
        assert_eq!(result.matched.len(), 1);
        assert_eq!(result.matched[0].pid, Some(4242));
        let formatted = format_oom_crashes(&result.matched);
        assert!(formatted[0].contains("V8 heap OOM crash report"));
        assert!(formatted[0].contains("pid 4242"));

        // PID mismatch rejects a fresh report.
        let mismatch = read_recent_oom_crashes_with_diagnostics(OomReadOptions {
            dir_override: Some(dir.clone()),
            target_pid: Some(7),
            now_ms: Some(now),
            ..Default::default()
        });
        assert!(mismatch.matched.is_empty());
        assert_eq!(mismatch.rejected.len(), 1);
        assert!(mismatch.rejected[0].1.contains("PID mismatch"));

        // Stale report beyond max age rejected.
        let stale = read_recent_oom_crashes_with_diagnostics(OomReadOptions {
            dir_override: Some(dir),
            max_age_ms: Some(24 * 60 * 60 * 1000),
            now_ms: Some(now + 25 * 60 * 60 * 1000),
            ..Default::default()
        });
        assert!(stale.matched.is_empty());
        assert!(stale.rejected[0].1.contains("stale"));
    }

    #[test]
    fn reliability_counters_track_unclean_and_clean_stops() {
        let tmp = TempDir::new("telemetry");
        let paths = paths_for(&tmp);
        std::env::remove_var("TRACE_MCP_TELEMETRY");
        std::env::remove_var("CI");

        // First start is clean (no prior run).
        assert!(!record_daemon_start(&paths, 100, 1_000));
        let counters = read_daemon_reliability_counters(&paths);
        assert_eq!(counters.starts, 1);
        assert_eq!(counters.unclean_stops, 0);

        // Second start without a clean stop records an unclean stop with the
        // previous PID + start time.
        assert!(record_daemon_start(&paths, 200, 2_000));
        let counters = read_daemon_reliability_counters(&paths);
        assert_eq!(counters.starts, 2);
        assert_eq!(counters.unclean_stops, 1);
        assert_eq!(counters.previous_pid, Some(100));
        assert_eq!(counters.previous_started_at, Some(1_000));

        // Clean stop then next start is clean again.
        record_daemon_clean_stop(&paths);
        assert!(!record_daemon_start(&paths, 300, 3_000));
        let counters = read_daemon_reliability_counters(&paths);
        assert_eq!(counters.starts, 3);
        assert_eq!(counters.unclean_stops, 1);
    }

    #[test]
    fn exit_breadcrumb_and_vitals_are_ndjson() {
        let tmp = TempDir::new("breadcrumb");
        let paths = paths_for(&tmp);
        write_exit_breadcrumb(&paths, Some(0), Some("SIGTERM"), 42);
        log_vitals(&paths, 2, 1, 42);
        let text = fs::read_to_string(&paths.daemon_log_path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let breadcrumb: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(breadcrumb["msg"], "Daemon exit (sync breadcrumb)");
        assert_eq!(breadcrumb["exitCode"], 0);
        assert_eq!(breadcrumb["shutdownReason"], "SIGTERM");
        assert_eq!(breadcrumb["uptimeSec"], 42);
        let vitals: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(vitals["msg"], "Daemon vitals");
        assert_eq!(vitals["projects_loaded"], 2);
    }

    #[test]
    fn version_drift_states() {
        let offline = check_cli_daemon_version_drift("1.0.0", None, None, false);
        assert_eq!(offline.status, "daemon_offline");
        assert!(!offline.drift);

        let older = check_cli_daemon_version_drift("1.0.0", Some("1.2.0"), None, true);
        assert!(older.drift);
        assert_eq!(older.status, "cli_older");
        assert!(older
            .warning
            .unwrap()
            .contains("is older than the running daemon"));

        let newer = check_cli_daemon_version_drift("2.0.0", Some("1.2.0"), None, true);
        assert_eq!(newer.status, "cli_newer");

        let sync = check_cli_daemon_version_drift("1.2.0", Some("1.2.0"), Some("1.2.0"), true);
        assert!(!sync.drift);
        assert_eq!(sync.status, "in_sync");

        let launcher_old =
            check_cli_daemon_version_drift("1.2.0", Some("1.2.0"), Some("1.0.0"), true);
        assert_eq!(launcher_old.status, "cli_newer");
        assert!(launcher_old
            .warning
            .unwrap()
            .contains("Control plane launcher"));

        let dev = check_cli_daemon_version_drift("0.0.0-dev", Some("1.0.0"), None, true);
        assert_eq!(dev.status, "dev_build");
    }
}
