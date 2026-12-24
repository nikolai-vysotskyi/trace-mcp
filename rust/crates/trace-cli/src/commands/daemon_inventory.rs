// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Process inventory mirroring `src/daemon/process-inventory.ts`: list every
//! trace-mcp process, classify its role, detect duplicate daemons / orphans,
//! and SIGTERM stray `serve-http` daemons on `daemon stop` (TRA-1607).

#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Daemon,
    StdioSession,
    DesktopApp,
    Cli,
    Unknown,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Daemon => "daemon",
            Role::StdioSession => "stdio-session",
            Role::DesktopApp => "desktop-app",
            Role::Cli => "cli",
            Role::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TraceMcpProcess {
    pub pid: i64,
    pub ppid: Option<i64>,
    pub rss_bytes: Option<u64>,
    pub age_sec: Option<i64>,
    pub command: String,
    pub role: Role,
    pub port: Option<u16>,
    pub is_self: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DaemonProcessReport {
    pub processes: Vec<TraceMcpProcess>,
    pub daemons: Vec<TraceMcpProcess>,
    pub duplicates: Vec<TraceMcpProcess>,
    pub orphans: Vec<TraceMcpProcess>,
    pub registered_pid: Option<i64>,
    pub list_failed: bool,
}

fn contains_serve_http(command: &str) -> bool {
    let bytes = command.as_bytes();
    let needle = b"serve-http";
    let mut start = 0usize;
    while let Some(idx) = command[start..].find("serve-http") {
        let pos = start + idx;
        let before_ok = pos == 0 || matches!(bytes[pos - 1], b' ' | b'\t' | b'/' | b'\\');
        let after_pos = pos + needle.len();
        let after_ok = after_pos == bytes.len() || matches!(bytes[after_pos], b' ' | b'\t' | b'=');
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn contains_token_boundary(command: &str, token: &str, before_extra: &[char]) -> bool {
    let bytes = command.as_bytes();
    let mut start = 0usize;
    while let Some(idx) = command[start..].find(token) {
        let pos = start + idx;
        let before_ok = pos == 0
            || matches!(bytes[pos - 1], b' ' | b'\t' | b'/' | b'\\' | b':')
            || before_extra.iter().any(|c| bytes[pos - 1] == *c as u8);
        let after_pos = pos + token.len();
        let after_ok = after_pos == bytes.len() || matches!(bytes[after_pos], b' ' | b'\t');
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

pub fn is_trace_mcp_command(command: &str) -> bool {
    if command.contains("trace-mcp")
        || command.contains("trace_mcp")
        || command.contains("serve-http")
        || command.contains("dist/proxy.js")
        || command.contains("dist\\proxy.js")
    {
        return true;
    }
    if contains_token_boundary(command, "cli.js", &[]) {
        return true;
    }
    contains_token_boundary(command, "bin/trace", &[])
}

fn parse_port_flag(command: &str) -> Option<u16> {
    let idx = command.find("--port")?;
    let rest = &command[idx + "--port".len()..];
    let rest = rest.trim_start_matches(|c: char| c == '=' || c.is_whitespace());
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u16>().ok()
}

/// Classify a command line into a role (and daemon listen port when present).
pub fn classify_trace_mcp_command(command: &str) -> (Role, Option<u16>) {
    if contains_serve_http(command) {
        return (Role::Daemon, parse_port_flag(command));
    }
    if !is_trace_mcp_command(command) {
        return (Role::Unknown, None);
    }
    if contains_token_boundary(command, "serve", &[])
        || command.contains("proxy.js")
        || command.contains("proxy-entry.js")
    {
        return (Role::StdioSession, None);
    }
    if command.contains(".app/Contents/") || command.contains(" --type=") {
        return (Role::DesktopApp, None);
    }
    (Role::Cli, None)
}

/// Parse `ps` ETIME (`[[D-]HH:]MM:SS`).
pub fn parse_etime(etime: &str) -> Option<i64> {
    let trimmed = etime.trim();
    let (days, rest) = match trimmed.split_once('-') {
        Some((d, rest)) => (d.parse::<i64>().ok()?, rest),
        None => (0, trimmed),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [m, s] => (0i64, m.parse::<i64>().ok()?, s.parse::<i64>().ok()?),
        [h, m, s] => (
            h.parse::<i64>().ok()?,
            m.parse::<i64>().ok()?,
            s.parse::<i64>().ok()?,
        ),
        _ => return None,
    };
    if minutes > 59 || seconds > 59 {
        return None;
    }
    Some(days * 86_400 + hours * 3600 + minutes * 60 + seconds)
}

fn truncate_command(command: &str, max: usize) -> String {
    if command.chars().count() > max {
        let mut out: String = command.chars().take(max).collect();
        out.push('…');
        out
    } else {
        command.to_string()
    }
}

/// Parse `ps -ax -o pid=,ppid=,rss=,etime=,command=` output.
pub fn parse_ps_output(output: &str) -> Vec<TraceMcpProcess> {
    let mut out = Vec::new();
    let self_pid = std::process::id() as i64;
    let parent_pid = parent_pid();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // Split the first four numeric/short fields off while keeping the
        // free-form command intact.
        let mut fields = line.split_whitespace();
        let (Some(pid_raw), Some(ppid_raw), Some(rss_raw), Some(etime_raw)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(pid) = pid_raw.parse::<i64>() else {
            continue;
        };
        let Ok(ppid) = ppid_raw.parse::<i64>() else {
            continue;
        };
        if !rss_raw.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(rss_kb) = rss_raw.parse::<u64>() else {
            continue;
        };
        if parse_etime(etime_raw).is_none() && !etime_raw.contains(':') {
            continue;
        }
        let Some(command_start) = find_command_start(line) else {
            continue;
        };
        let command = line[command_start..].trim();
        if command.is_empty() {
            continue;
        }
        if !is_trace_mcp_command(command) {
            continue;
        }
        if pid == self_pid || parent_pid == Some(pid) {
            continue;
        }
        let (role, port) = classify_trace_mcp_command(command);
        if role == Role::Unknown {
            continue;
        }
        out.push(TraceMcpProcess {
            pid,
            ppid: Some(ppid),
            rss_bytes: Some(rss_kb * 1024),
            age_sec: parse_etime(etime_raw),
            command: truncate_command(command, 220),
            role,
            port,
            is_self: false,
        });
    }
    out
}

fn find_command_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut idx = 0usize;
    let mut fields = 0usize;
    while idx < bytes.len() && fields < 4 {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            return None;
        }
        while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        fields += 1;
    }
    if fields < 4 {
        return None;
    }
    while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    if idx < bytes.len() {
        Some(idx)
    } else {
        None
    }
}

fn parent_pid() -> Option<i64> {
    #[cfg(unix)]
    {
        Some(unsafe { libc::getppid() as i64 })
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn run_ps() -> Option<Vec<TraceMcpProcess>> {
    let out = Command::new("ps")
        .args(["-ax", "-o", "pid=,ppid=,rss=,etime=,command="])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_ps_output(&String::from_utf8_lossy(&out.stdout)))
}

/// List every trace-mcp process on this machine (never throws).
pub fn list_trace_mcp_processes() -> (Vec<TraceMcpProcess>, bool) {
    match run_ps() {
        Some(processes) => (processes, false),
        None => (Vec::new(), true),
    }
}

fn oldest_first(daemons: &[TraceMcpProcess]) -> Vec<TraceMcpProcess> {
    let mut sorted = daemons.to_vec();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.age_sec.unwrap_or(0)));
    sorted
}

/// Split an inventory into duplicates and orphans.
pub fn diagnose_processes(
    processes: Vec<TraceMcpProcess>,
    registered_pid: Option<i64>,
    launchd_loaded: Option<bool>,
) -> DaemonProcessReport {
    let daemons: Vec<TraceMcpProcess> = processes
        .iter()
        .filter(|p| p.role == Role::Daemon)
        .cloned()
        .collect();
    let mut duplicates = Vec::new();
    if daemons.len() > 1 {
        let oldest = oldest_first(&daemons);
        let keeper = match registered_pid {
            Some(pid) if daemons.iter().any(|d| d.pid == pid) => Some(pid),
            _ => oldest.first().map(|d| d.pid),
        };
        duplicates = daemons
            .iter()
            .filter(|d| Some(d.pid) != keeper)
            .cloned()
            .collect();
    }
    let orphans: Vec<TraceMcpProcess> = processes
        .iter()
        .filter(|p| {
            if p.ppid != Some(1) {
                return false;
            }
            if p.role == Role::StdioSession {
                return true;
            }
            p.role == Role::Daemon && daemons.len() > 1 && launchd_loaded == Some(false)
        })
        .cloned()
        .collect();
    DaemonProcessReport {
        processes,
        daemons,
        duplicates,
        orphans,
        registered_pid,
        list_failed: false,
    }
}

/// SIGTERM every `serve-http` daemon except ourselves; returns signalled PIDs.
pub fn signal_daemons(signal: i32) -> Vec<i64> {
    // nextest runs tests in sibling processes sharing one PID namespace, so a
    // `daemon stop` sweep during one test would kill `serve-http` daemons
    // started by other tests. Tests that exercise `daemon stop` set this to
    // keep the sweep from crossing test boundaries.
    if std::env::var_os("TRACE_MCP_TEST_NO_DAEMON_SWEEP").is_some() {
        return Vec::new();
    }
    let (processes, _) = list_trace_mcp_processes();
    let mut signalled = Vec::new();
    let self_pid = std::process::id() as i64;
    for proc_info in processes {
        if proc_info.role != Role::Daemon || proc_info.pid == self_pid {
            continue;
        }
        #[cfg(unix)]
        unsafe {
            if libc::kill(proc_info.pid as libc::pid_t, signal) == 0 {
                signalled.push(proc_info.pid);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = signal;
        }
    }
    signalled
}

fn format_bytes(bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) => format!("{} MB", (bytes as f64 / 1_048_576.0).round() as i64),
        None => "unknown RSS".to_string(),
    }
}

fn format_age(age_sec: Option<i64>) -> String {
    let Some(age) = age_sec else {
        return "age unknown".to_string();
    };
    if age < 90 {
        format!("{age}s")
    } else if age < 5400 {
        format!("{}m", age / 60)
    } else {
        format!("{}h{}m", age / 3600, (age % 3600) / 60)
    }
}

/// Human-readable lines for `doctor` and `daemon status`.
pub fn format_process_report(report: &DaemonProcessReport) -> Vec<String> {
    if report.list_failed {
        return vec![
            "Processes: could not list processes on this machine (ps unavailable).".to_string(),
        ];
    }
    if report.processes.is_empty() {
        return vec!["Processes: no other trace-mcp processes running.".to_string()];
    }
    let mut lines = vec![format!(
        "Processes: {} trace-mcp process(es), {} daemon(s).",
        report.processes.len(),
        report.daemons.len()
    )];
    for proc_info in &report.processes {
        let mut tags = vec![proc_info.role.as_str().to_string()];
        if proc_info.role == Role::Daemon {
            if let Some(port) = proc_info.port {
                tags.push(format!("port {port}"));
            }
        }
        if report.duplicates.iter().any(|d| d.pid == proc_info.pid) {
            tags.push("DUPLICATE daemon".to_string());
        }
        if report.orphans.iter().any(|o| o.pid == proc_info.pid) {
            tags.push("ORPHAN".to_string());
        }
        if report.registered_pid == Some(proc_info.pid) {
            tags.push("registered".to_string());
        }
        lines.push(format!(
            "  pid {} [{}] {}, {}, ppid {} — {}",
            proc_info.pid,
            tags.join(", "),
            format_bytes(proc_info.rss_bytes),
            format_age(proc_info.age_sec),
            proc_info
                .ppid
                .map(|p| p.to_string())
                .unwrap_or_else(|| "?".to_string()),
            proc_info.command
        ));
    }
    if !report.duplicates.is_empty() {
        lines.push(format!(
            "  WARNING: {} daemons running — single-daemon invariant broken. Stop the extras with `trace-mcp daemon stop` (now kills all daemons, TRA-1607).",
            report.duplicates.len() + 1
        ));
    }
    if !report.orphans.is_empty() {
        lines.push(format!(
            "  WARNING: {} orphaned session(s) (parent gone, ppid 1) — these burn watchers + CPU with nobody consuming the results.",
            report.orphans.len()
        ));
    }
    lines
}

/// JSON projection used by tests/diagnostics when needed.
pub fn process_to_json(proc_info: &TraceMcpProcess) -> Value {
    json!({
        "pid": proc_info.pid,
        "ppid": proc_info.ppid,
        "rssBytes": proc_info.rss_bytes,
        "ageSec": proc_info.age_sec,
        "command": proc_info.command,
        "role": proc_info.role.as_str(),
        "port": proc_info.port,
        "isSelf": proc_info.is_self,
    })
}

/// Convenience for callers that only need the basename check.
pub fn is_daemon_log_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .file_name()
            .map(|name| name == "daemon.log")
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_commands() {
        assert_eq!(
            classify_trace_mcp_command("/usr/local/bin/node /x/dist/cli.js serve-http --port 3741")
                .0,
            Role::Daemon
        );
        assert_eq!(
            classify_trace_mcp_command("trace-mcp serve-http --port=4000").1,
            Some(4000)
        );
        assert_eq!(
            classify_trace_mcp_command("trace-mcp serve").0,
            Role::StdioSession
        );
        assert_eq!(classify_trace_mcp_command("trace-mcp doctor").0, Role::Cli);
        assert_eq!(classify_trace_mcp_command("vim foo.txt").0, Role::Unknown);
    }

    #[test]
    fn parses_ps_output_and_filters_self() {
        let self_pid = std::process::id();
        let output = format!(
            "{self_pid} 1 12345 00:10 /usr/local/bin/trace serve-http --port 3741\n\
998877 1 2048 2-03:04:05 /usr/local/bin/node /x/dist/cli.js serve --stdio\n\
123 1 10 00:01 unrelated-daemon --flag\n"
        );
        let parsed = parse_ps_output(&output);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].pid, 998877);
        assert_eq!(parsed[0].role, Role::StdioSession);
        assert_eq!(parsed[0].rss_bytes, Some(2048 * 1024));
        assert_eq!(parsed[0].age_sec, Some(2 * 86_400 + 3 * 3600 + 4 * 60 + 5));
    }

    #[test]
    fn etime_and_duplicate_detection() {
        assert_eq!(parse_etime("00:10"), Some(10));
        assert_eq!(parse_etime("01:02:03"), Some(3723));
        assert_eq!(parse_etime("2-00:00:01"), Some(172_801));
        assert_eq!(parse_etime("bogus"), None);

        let mk = |pid: i64, age: i64| TraceMcpProcess {
            pid,
            ppid: Some(1),
            rss_bytes: Some(10 * 1024 * 1024),
            age_sec: Some(age),
            command: "trace-mcp serve-http --port 3741".to_string(),
            role: Role::Daemon,
            port: Some(3741),
            is_self: false,
        };
        let report = diagnose_processes(vec![mk(10, 100), mk(20, 500)], Some(10), Some(true));
        assert_eq!(report.daemons.len(), 2);
        assert_eq!(report.duplicates.len(), 1);
        assert_eq!(report.duplicates[0].pid, 20);
        let lines = format_process_report(&report);
        assert!(lines
            .iter()
            .any(|l| l.contains("Processes: 2 trace-mcp process(es), 2 daemon(s).")));
        assert!(lines.iter().any(|l| l.contains("DUPLICATE daemon")));
    }

    #[test]
    fn formats_empty_and_failed_reports() {
        let empty = format_process_report(&DaemonProcessReport::default());
        assert_eq!(empty[0], "Processes: no other trace-mcp processes running.");
        let failed = format_process_report(&DaemonProcessReport {
            list_failed: true,
            ..Default::default()
        });
        assert!(failed[0].contains("could not list processes"));
    }

    #[test]
    fn detects_daemon_log_basename() {
        assert!(is_daemon_log_path(Path::new("/tmp/x/daemon.log")));
        assert!(!is_daemon_log_path(Path::new("daemon.log")));
        assert!(!is_daemon_log_path(Path::new("/tmp/x/daemon.log.1")));
    }
}
