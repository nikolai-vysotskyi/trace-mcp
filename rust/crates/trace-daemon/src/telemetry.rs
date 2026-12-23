// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon-global telemetry for unresolvable `/mcp` project resolutions.
//!
//! Mirrors `src/daemon/resolution-telemetry.ts` (TRA-1791): when `/mcp`
//! cannot route a request (`ambiguous` or `no-projects`), counters are bumped
//! and a snapshot is persisted best-effort to
//! `<data_dir>/status/trace-mcp-daemon.json` so the guard hook can tell
//! "consultation is impossible" apart from "the agent skipped it".
//! Telemetry never throws or breaks request handling.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::time::iso8601_now;

pub const RESOLUTION_TELEMETRY_SCHEMA: u32 = 1;
pub const DAEMON_STATUS_NAME: &str = "trace-mcp-daemon.json";
pub const KIND_AMBIGUOUS: &str = "ambiguous";
pub const KIND_NO_PROJECTS: &str = "no-projects";

/// Path of the daemon-global resolution telemetry snapshot.
pub fn daemon_status_path(data_dir: &Path) -> PathBuf {
    data_dir.join("status").join(DAEMON_STATUS_NAME)
}

#[derive(Debug, Default)]
struct TelemetryState {
    unresolvable_total: u64,
    dangerous_hints_total: u64,
    last_unresolvable_at: Option<String>,
    last_resolution: Option<&'static str>,
    last_hinted_root: Option<String>,
    last_hint_reason: Option<String>,
}

#[derive(Debug, Serialize)]
struct DaemonStatusSnapshot {
    schema: u32,
    pid: u32,
    started_at: String,
    updated_at: String,
    unresolvable_total: u64,
    dangerous_hints_total: u64,
    last_unresolvable_at: Option<String>,
    last_resolution: Option<&'static str>,
    last_hinted_root: Option<String>,
    last_hint_reason: Option<String>,
}

/// Process-local telemetry counters + started timestamp (owned by `State`).
#[derive(Debug)]
pub struct ResolutionTelemetry {
    started_at: String,
    state: Mutex<TelemetryState>,
}

impl Default for ResolutionTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl ResolutionTelemetry {
    pub fn new() -> Self {
        Self {
            started_at: iso8601_now(),
            state: Mutex::new(TelemetryState::default()),
        }
    }

    /// Record one unresolvable `/mcp` resolution and persist the snapshot.
    /// `dangerous_hint` is the dropped hint `(root, reason)` when one existed.
    pub fn record(
        &self,
        data_dir: &Path,
        kind: &'static str,
        dangerous_hint: Option<(&str, &str)>,
    ) {
        let snapshot = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.unresolvable_total = state.unresolvable_total.saturating_add(1);
            state.last_unresolvable_at = Some(iso8601_now());
            state.last_resolution = Some(kind);
            if let Some((root, reason)) = dangerous_hint {
                state.dangerous_hints_total = state.dangerous_hints_total.saturating_add(1);
                state.last_hinted_root = Some(root.to_string());
                state.last_hint_reason = Some(reason.to_string());
            }
            DaemonStatusSnapshot {
                schema: RESOLUTION_TELEMETRY_SCHEMA,
                pid: std::process::id(),
                started_at: self.started_at.clone(),
                updated_at: iso8601_now(),
                unresolvable_total: state.unresolvable_total,
                dangerous_hints_total: state.dangerous_hints_total,
                last_unresolvable_at: state.last_unresolvable_at.clone(),
                last_resolution: state.last_resolution,
                last_hinted_root: state.last_hinted_root.clone(),
                last_hint_reason: state.last_hint_reason.clone(),
            }
        };
        let _ = write_snapshot(data_dir, &snapshot);
    }
}

fn write_snapshot(data_dir: &Path, snapshot: &DaemonStatusSnapshot) -> std::io::Result<()> {
    let status_dir = data_dir.join("status");
    fs::create_dir_all(&status_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&status_dir, fs::Permissions::from_mode(0o700));
    }
    let payload = serde_json::to_vec(snapshot).map_err(std::io::Error::other)?;
    let target = status_dir.join(DAEMON_STATUS_NAME);
    let tmp = status_dir.join(format!("{DAEMON_STATUS_NAME}.tmp.{}", std::process::id()));
    fs::write(&tmp, payload)?;
    fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}
