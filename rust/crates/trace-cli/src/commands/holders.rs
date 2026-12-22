// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Index-DB holder markers (`<db>.holders/<id>.json`) mirroring
//! `src/db-holders.ts` read/liveness semantics.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use trace_core::normalize_abs;

use super::paths::parse_iso_ms;

/// A holder marker older than this is dead regardless of PID liveness.
pub const HOLDER_TTL_MS: i64 = 24 * 60 * 60 * 1000;

pub fn holders_dir(db_path: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.holders", db_path.to_string_lossy()))
}

fn process_alive(pid: i64) -> bool {
    // Signal APIs take pid_t (i32 on supported POSIX targets); range-check so
    // an oversized PID cannot wrap through the cast.
    if !(1..=i32::MAX as i64).contains(&pid) {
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

fn holder_is_live(pid: i64, started_at: &str) -> bool {
    let Some(started_ms) = parse_iso_ms(started_at) else {
        return false;
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    if now_ms - started_ms > HOLDER_TTL_MS {
        return false;
    }
    process_alive(pid)
}

/// True when any live holder marker for `db_path` names a root other than
/// `exclude_root`. Dead/malformed markers are reaped opportunistically.
/// Returns `Err` when the holders directory exists but cannot be read — callers
/// on deletion paths must treat that as "held" (`has_live_holder_or_unknown`).
pub fn has_live_holder(db_path: &Path, exclude_root: Option<&str>) -> Result<bool, String> {
    let dir = holders_dir(db_path);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.to_string()),
    };
    let exclude = exclude_root.map(|r| normalize_abs(Path::new(r)).to_string_lossy().into_owned());
    let mut any = false;
    for entry in entries {
        let Ok(entry) = entry else {
            // Cannot enumerate reliably -> treat as unreadable/held.
            return Err("failed to read holder entry".to_string());
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        let path = entry.path();
        let parsed = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let usable = parsed.as_ref().and_then(|v| {
            let pid = v.get("pid").and_then(Value::as_i64)?;
            let root = v.get("root").and_then(Value::as_str)?;
            let started = v.get("startedAt").and_then(Value::as_str)?;
            Some((pid, root.to_string(), started.to_string()))
        });
        let Some((pid, root, started)) = usable else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if !holder_is_live(pid, &started) {
            let _ = fs::remove_file(&path);
            continue;
        }
        let abs_root = normalize_abs(Path::new(&root))
            .to_string_lossy()
            .into_owned();
        if exclude.as_deref() == Some(abs_root.as_str()) {
            continue;
        }
        any = true;
    }
    Ok(any)
}

/// `has_live_holder` that answers `true` when the holder directory cannot be
/// read (fail toward keeping the DB).
pub fn has_live_holder_or_unknown(db_path: &Path, exclude_root: Option<&str>) -> bool {
    has_live_holder(db_path, exclude_root).unwrap_or(true)
}
