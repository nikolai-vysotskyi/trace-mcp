// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Per-project reindex PID lock (`<data_dir>/locks/<hash>-reindex.pid`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::paths::{ensure_global_dirs, Paths};
use super::registry::is_ephemeral_project_root;

pub struct LockGuard {
    path: PathBuf,
    owner_pid: i64,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        // Defensive guard mirroring TS `releaseLock`: only unlink when the
        // lock still names this process (a crashed/reclaimed lock might now
        // belong to someone else).
        if let Ok(raw) = fs::read_to_string(&self.path) {
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if let Some(pid) = value.get("pid").and_then(Value::as_i64) {
                    if pid != self.owner_pid {
                        return;
                    }
                }
            }
        }
        let _ = fs::remove_file(&self.path);
    }
}

pub enum LockOutcome {
    Acquired(LockGuard),
    Busy,
}

fn hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            return String::from_utf8_lossy(&buf[..end]).into_owned();
        }
    }
    std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_string())
}

fn process_alive(pid: i64) -> bool {
    if pid <= 0 {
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
        let _ = pid;
        false
    }
}

fn holder_alive(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let pid = value.get("pid").and_then(Value::as_i64).unwrap_or(0);
    let host = value.get("hostname").and_then(Value::as_str).unwrap_or("");
    let local = hostname();
    let same_host = host.is_empty() || host == local;
    if same_host {
        process_alive(pid)
    } else {
        // Different host — cannot probe; TS treats as stale and reclaims.
        false
    }
}

pub fn lock_name_for(paths: &Paths, project_root: &Path) -> PathBuf {
    let abs = trace_core::normalize_abs(project_root);
    let abs_str = abs.to_string_lossy();
    let hash = trace_core::project_hash(&abs_str);
    let _ = is_ephemeral_project_root(&abs);
    paths.locks_dir.join(format!("{hash}-reindex.pid"))
}

fn lock_payload(op: &str) -> String {
    json!({
        "pid": std::process::id(),
        "started_at": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        "hostname": hostname(),
        "op": op,
    })
    .to_string()
}

/// Atomically publish `body` at `path` under O_EXCL semantics: write a unique
/// tmp file, then hard-link it into place (link fails with EEXIST if another
/// writer claimed the lock first). Mirrors TS pid-lock's tmp + linkSync.
fn publish_lock_file(path: &Path, body: &str) -> std::io::Result<()> {
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "lock.pid".to_string());
    let tmp = path.with_file_name(format!(
        ".{base}.tmp.{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(body.as_bytes())?;
        let _ = file.sync_all();
        drop(file);
        #[cfg(unix)]
        super::paths::set_mode(&tmp, 0o600);
        fs::hard_link(&tmp, path)
    })();
    let _ = fs::remove_file(&tmp);
    result
}

fn try_claim(path: &Path, op: &str) -> Option<LockGuard> {
    let body = lock_payload(op);
    match publish_lock_file(path, &body) {
        Ok(()) => Some(LockGuard {
            path: path.to_path_buf(),
            owner_pid: std::process::id() as i64,
        }),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            if holder_alive(path) {
                return None;
            }
            let _ = fs::remove_file(path);
            match publish_lock_file(path, &body) {
                Ok(()) => Some(LockGuard {
                    path: path.to_path_buf(),
                    owner_pid: std::process::id() as i64,
                }),
                Err(_) => None,
            }
        }
        Err(_) => None,
    }
}

/// Try to acquire the reindex lock, reclaiming stale locks from dead PIDs.
pub fn acquire_reindex_lock(paths: &Paths, project_root: &Path, op: &str) -> LockOutcome {
    let _ = ensure_global_dirs(paths);
    let _ = fs::create_dir_all(&paths.locks_dir);
    let path = lock_name_for(paths, project_root);
    match try_claim(&path, op) {
        Some(guard) => LockOutcome::Acquired(guard),
        None => LockOutcome::Busy,
    }
}

/// Acquire a named pid lock under `locks/<name>.pid`, polling for up to
/// `wait_ms` (mirrors TS `acquireLock`/`tryAcquireConfigLock`). Returns `None`
/// when another live process still holds it after the wait.
pub fn acquire_named_lock(paths: &Paths, name: &str, op: &str, wait_ms: u64) -> Option<LockGuard> {
    let _ = ensure_global_dirs(paths);
    let _ = fs::create_dir_all(&paths.locks_dir);
    let path = paths.locks_dir.join(format!("{name}.pid"));
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        if let Some(guard) = try_claim(&path, op) {
            return Some(guard);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    #[test]
    fn named_lock_serialises_and_releases() {
        let tmp = TempDir::new("lock-test");
        let paths = Paths::with_home(tmp.join("home"));
        let guard = acquire_named_lock(&paths, "global-config", "test", 20).expect("first lock");
        let lock_path = paths.locks_dir.join("global-config.pid");
        assert!(lock_path.is_file());
        assert!(acquire_named_lock(&paths, "global-config", "test-2", 60).is_none());
        drop(guard);
        assert!(!lock_path.exists());
        let again = acquire_named_lock(&paths, "global-config", "test-3", 60).expect("reacquire");
        drop(again);
    }
}
