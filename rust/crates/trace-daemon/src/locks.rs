// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Lock/claim primitives mirrored from the TS daemon:
//!
//! - per-project PID locks (`<data_dir>/locks/<projectHash>-<op>.pid`,
//!   `src/utils/pid-lock.ts`) with atomic claim + stale recovery;
//! - index-DB holder markers (`<db>.holders/<sha256(root)[:16]>.json`,
//!   `src/db-holders.ts`) so a deleting project never unlinks a DB another
//!   root still holds;
//! - the daemon PID file (`<data_dir>/daemon.pid`, `<pid>\n[token]\n`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use trace_core::normalize_abs;

use crate::time::{iso8601_from_ms, iso8601_now, now_ms, parse_iso8601_ms, uuid_v4};

/// Forward `reindex` / embed locks to the probe contract.
pub const HOLDER_TTL_MS: u64 = 24 * 60 * 60 * 1000;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Lock payload written to `<locks>/<name>.pid`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LockHolder {
    pub pid: u32,
    pub started_at: u64,
    pub hostname: String,
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub stack: Option<String>,
}

/// Error returned when a live process (or same-host pid) holds a lock.
#[derive(Debug, Clone)]
pub struct LockError {
    pub message: String,
    pub holder: Option<LockHolder>,
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LockError {}

/// RAII claim for `<locks>/<name>.pid`; removes the file on drop.
#[derive(Debug)]
pub struct LockHandle {
    file_path: PathBuf,
}

impl LockHandle {
    /// Absolute path of the claimed PID file.
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }
}

impl Drop for LockHandle {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file_path);
    }
}

fn process_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM = process exists but owned by another user → alive.
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        // Best-effort on non-Unix; assume alive so we fail toward isolation.
        let _ = pid;
        true
    }
}

fn system_hostname() -> &'static str {
    static HOSTNAME: OnceLock<String> = OnceLock::new();
    HOSTNAME
        .get_or_init(|| {
            #[cfg(unix)]
            {
                let mut buf = [0u8; 256];
                let rc =
                    unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
                if rc == 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    if let Ok(name) = std::str::from_utf8(&buf[..end]) {
                        let name = name.trim();
                        if !name.is_empty() {
                            return name.to_string();
                        }
                    }
                }
            }
            std::env::var("HOSTNAME")
                .or_else(|_| std::env::var("COMPUTERNAME"))
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "localhost".to_string())
        })
        .as_str()
}

fn read_lock_holder(file_path: &Path) -> Option<LockHolder> {
    let raw = fs::read_to_string(file_path).ok()?;
    let parsed: LockHolder = serde_json::from_str(&raw).ok()?;
    if parsed.pid == 0 || parsed.hostname.is_empty() || parsed.op.is_empty() {
        return None;
    }
    Some(parsed)
}

/// Acquire the per-target PID lock `name` inside `lock_dir`.
///
/// Claim is exclusive (temp file + hard link). A stale lock (dead pid,
/// unparseable payload, or a different host we cannot probe) is reclaimed
/// once; a live holder on this host yields [`LockError`] with the holder
/// attribution.
pub fn acquire_lock(lock_dir: &Path, name: &str, op: &str) -> Result<LockHandle, LockError> {
    fs::create_dir_all(lock_dir).map_err(|e| LockError {
        message: format!("failed to create lock dir {}: {e}", lock_dir.display()),
        holder: None,
    })?;
    let file_path = lock_dir.join(format!("{name}.pid"));
    let hostname = system_hostname();

    for attempt in 0..2 {
        let payload = LockHolder {
            pid: std::process::id(),
            started_at: now_ms(),
            hostname: hostname.to_string(),
            op: op.to_string(),
            stack: None,
        };
        let tmp = lock_dir.join(format!(
            "{name}.pid.tmp.{}.{}.{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::SeqCst),
            uuid_v4()
        ));
        let write_result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            let rendered = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
            file.write_all(rendered.as_bytes())?;
            // The payload is an advisory ephemeral claim; a crash can leave a
            // truncated file which stale recovery already treats as reclaimable.
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(LockError {
                message: format!("failed to write lock payload: {err}"),
                holder: None,
            });
        }

        match fs::hard_link(&tmp, &file_path) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
                return Ok(LockHandle { file_path });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
                let holder = read_lock_holder(&file_path);
                let stale = match &holder {
                    None => true,
                    Some(h) => h.hostname != hostname || !process_is_alive(h.pid),
                };
                if stale {
                    if attempt == 0 {
                        let _ = fs::remove_file(&file_path);
                        continue;
                    }
                    let holder = read_lock_holder(&file_path);
                    return Err(LockError {
                        message: format!(
                            "{op} lock busy (holder changed while reclaiming): {}",
                            file_path.display()
                        ),
                        holder,
                    });
                }
                let holder = holder.expect("live branch has a parsed holder");
                return Err(LockError {
                    message: format!(
                        "{op} lock is held by pid {} on {} since {} ({})",
                        holder.pid,
                        holder.hostname,
                        iso8601_from_ms(holder.started_at),
                        holder.op
                    ),
                    holder: Some(holder),
                });
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(LockError {
                    message: format!("failed to claim lock {}: {err}", file_path.display()),
                    holder: None,
                });
            }
        }
    }

    Err(LockError {
        message: format!("failed to acquire {op} lock {}", file_path.display()),
        holder: None,
    })
}

/// Read the current holder of `<lock_dir>/<name>.pid` without claiming it.
pub fn read_lock_holder_for(lock_dir: &Path, name: &str) -> Option<LockHolder> {
    read_lock_holder(&lock_dir.join(format!("{name}.pid")))
}

// ── Index-DB holder markers ───────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
struct HolderFile {
    pid: u32,
    root: String,
    #[serde(rename = "startedAt")]
    started_at: String,
}

/// Directory holding the markers for one index DB (`<dbPath>.holders`).
pub fn holders_dir(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(".holders");
    PathBuf::from(os)
}

fn holder_id(root: &str) -> String {
    let abs = normalize_abs(Path::new(root));
    let mut hasher = Sha256::new();
    hasher.update(abs.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn holder_is_live(holder: &HolderFile) -> bool {
    let Some(started) = parse_iso8601_ms(&holder.started_at) else {
        return false;
    };
    let now = now_ms();
    if now.saturating_sub(started) > HOLDER_TTL_MS {
        return false;
    }
    process_is_alive(holder.pid)
}

/// RAII marker written by this process when it opens a project's DB.
#[derive(Debug)]
pub struct DbHolderGuard {
    file_path: PathBuf,
}

impl DbHolderGuard {
    /// Path of this holder's marker JSON.
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }
}

impl Drop for DbHolderGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file_path);
    }
}

/// Write this process's holder marker for `(db_path, root)`.
pub fn announce_db_holder(db_path: &Path, root: &str) -> std::io::Result<DbHolderGuard> {
    let abs_root = normalize_abs(Path::new(root));
    let abs_root_str = abs_root.to_string_lossy().into_owned();
    let dir = holders_dir(db_path);
    fs::create_dir_all(&dir)?;
    let file_path = dir.join(format!("{}.json", holder_id(&abs_root_str)));
    let holder = HolderFile {
        pid: std::process::id(),
        root: abs_root_str,
        started_at: iso8601_now(),
    };
    let rendered = serde_json::to_string(&holder)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(&file_path, rendered)?;
    Ok(DbHolderGuard { file_path })
}

/// Roots whose live holder markers claim `db_path`, excluding `exclude_root`.
/// Dead markers are unlinked opportunistically; an unreadable directory (other
/// than missing) is returned as an error so deletion paths can fail safe.
pub fn live_holder_roots(
    db_path: &Path,
    exclude_root: Option<&str>,
) -> std::io::Result<Vec<String>> {
    let dir = holders_dir(db_path);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let exclude = exclude_root.map(|r| normalize_abs(Path::new(r)).to_string_lossy().into_owned());
    let mut roots = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let parsed = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<HolderFile>(&raw).ok());
        match parsed {
            Some(holder)
                if holder.pid != 0 && !holder.root.is_empty() && holder_is_live(&holder) =>
            {
                let root = normalize_abs(Path::new(&holder.root))
                    .to_string_lossy()
                    .into_owned();
                if exclude.as_deref() != Some(root.as_str()) {
                    roots.push(root);
                }
            }
            _ => {
                let _ = fs::remove_file(&path);
            }
        }
    }
    Ok(roots)
}

/// True when any root other than `exclude_root` currently holds `db_path`.
pub fn has_live_holder(db_path: &Path, exclude_root: Option<&str>) -> bool {
    live_holder_roots(db_path, exclude_root)
        .map(|roots| !roots.is_empty())
        .unwrap_or(false)
}

/// Deletion-path variant: an unreadable holder directory means "in use".
pub fn has_live_holder_or_unknown(db_path: &Path, exclude_root: Option<&str>) -> bool {
    live_holder_roots(db_path, exclude_root)
        .map(|roots| !roots.is_empty())
        .unwrap_or(true)
}

/// Recursively remove the `<db>.holders` directory (best effort).
pub fn remove_holders_dir(db_path: &Path) {
    let dir = holders_dir(db_path);
    if let Err(err) = fs::remove_dir_all(&dir) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!(
                "trace-daemon: failed to remove holders dir {}: {err}",
                dir.display()
            );
        }
    }
}

// ── DB family cleanup helpers ────────────────────────────────────────────

/// Every on-disk companion of a `<name>.db` base path (mirrors TS
/// `DB_FAMILY_SUFFIXES`; `<db>.holders/` is handled separately).
pub const DB_FAMILY_SUFFIXES: &[&str] = &["", "-wal", "-shm", "-journal", ".watcher-snapshot"];

/// Paths of the DB family members for `db_path`.
pub fn db_family_paths(db_path: &Path) -> Vec<PathBuf> {
    let base_str = db_path.to_string_lossy().into_owned();
    DB_FAMILY_SUFFIXES
        .iter()
        .map(|suffix| PathBuf::from(format!("{base_str}{suffix}")))
        .collect()
}

/// Outcome of one best-effort unlink.
#[derive(Debug)]
pub struct UnlinkOutcome {
    pub deleted: bool,
    pub bytes: u64,
    pub error: Option<String>,
}

/// Stat then unlink `path`; missing files are a silent no-op.
pub fn try_unlink(path: &Path) -> UnlinkOutcome {
    let bytes = match fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return UnlinkOutcome {
                deleted: false,
                bytes: 0,
                error: None,
            }
        }
        Err(err) => {
            return UnlinkOutcome {
                deleted: false,
                bytes: 0,
                error: Some(format!("{}: {err}", path.display())),
            }
        }
    };
    match fs::remove_file(path) {
        Ok(()) => UnlinkOutcome {
            deleted: true,
            bytes,
            error: None,
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => UnlinkOutcome {
            deleted: false,
            bytes: 0,
            error: None,
        },
        Err(err) => UnlinkOutcome {
            deleted: false,
            bytes: 0,
            error: Some(format!("{}: {err}", path.display())),
        },
    }
}

// ── Daemon PID file ──────────────────────────────────────────────────────

/// `<data_dir>/daemon.pid`.
pub fn daemon_pid_path(data_dir: &Path) -> PathBuf {
    normalize_abs(data_dir).join("daemon.pid")
}

fn process_start_token(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let close = stat.rfind(')')?;
        let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        // After comm, field 22 (starttime) is index 19.
        let starttime = fields.get(19)?;
        if starttime.chars().all(|c| c.is_ascii_digit()) && !starttime.is_empty() {
            return Some(format!("linux:{starttime}"));
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// Guard for `<data_dir>/daemon.pid`; removes the file on drop when it still
/// names this process.
#[derive(Debug)]
pub struct DaemonPidFile {
    path: PathBuf,
    pid: u32,
}

impl DaemonPidFile {
    /// Path of the PID file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DaemonPidFile {
    fn drop(&mut self) {
        let owns = fs::read_to_string(&self.path)
            .ok()
            .and_then(|raw| raw.lines().next().map(str::trim).map(str::to_string))
            .and_then(|first| first.parse::<u32>().ok())
            .map(|pid| pid == self.pid)
            .unwrap_or(false);
        if owns {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Write this process's `daemon.pid` (`<pid>\n[token]\n`).
pub fn write_daemon_pid_file(data_dir: &Path) -> std::io::Result<DaemonPidFile> {
    let path = daemon_pid_path(data_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let pid = std::process::id();
    let body = match process_start_token(pid) {
        Some(token) => format!("{pid}\n{token}\n"),
        None => format!("{pid}\n"),
    };
    fs::write(&path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(DaemonPidFile { path, pid })
}

/// Remove `daemon.pid` unconditionally (best effort).
pub fn clear_daemon_pid_file(data_dir: &Path) {
    let _ = fs::remove_file(daemon_pid_path(data_dir));
}

/// Convenience sleep used by retry loops in tests/daemon internals.
pub fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    #[test]
    fn lock_acquire_refuse_and_release() {
        let tmp = TempDir::new("pid-lock");
        let locks = tmp.path().join("locks");
        let guard = acquire_lock(&locks, "abc-reindex", "reindex").unwrap();
        assert!(guard.file_path().is_file());
        let holder = read_lock_holder_for(&locks, "abc-reindex").unwrap();
        assert_eq!(holder.pid, std::process::id());
        assert_eq!(holder.op, "reindex");

        // Live holder on this host (same process) refuses a second claim.
        let err = acquire_lock(&locks, "abc-reindex", "reindex-file").unwrap_err();
        let err_holder = err.holder.expect("holder attribution");
        assert_eq!(err_holder.pid, std::process::id());
        assert!(err.message.contains("lock is held by pid"));

        drop(guard);
        assert!(!locks.join("abc-reindex.pid").exists());
        // After release a new claim succeeds.
        let _again = acquire_lock(&locks, "abc-reindex", "reindex").unwrap();
    }

    fn write_raw_holder(path: &Path, holder: &LockHolder) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_string(holder).unwrap()).unwrap();
    }

    #[test]
    fn stale_dead_and_malformed_locks_are_reclaimed() {
        let tmp = TempDir::new("pid-lock-stale");
        let locks = tmp.path().join("locks");
        let file = locks.join("p-reindex.pid");

        // Dead pid on the same host.
        write_raw_holder(
            &file,
            &LockHolder {
                pid: 2_000_000_000,
                started_at: now_ms(),
                hostname: system_hostname().to_string(),
                op: "reindex".into(),
                stack: None,
            },
        );
        let guard = acquire_lock(&locks, "p-reindex", "reindex").unwrap();
        assert!(guard.file_path().is_file());
        drop(guard);

        // Malformed payload.
        fs::write(&file, "not json").unwrap();
        let guard = acquire_lock(&locks, "p-reindex", "reindex").unwrap();
        drop(guard);

        // Different host (cannot probe) is treated as stale.
        write_raw_holder(
            &file,
            &LockHolder {
                pid: std::process::id(),
                started_at: now_ms(),
                hostname: "some-other-host".into(),
                op: "reindex".into(),
                stack: None,
            },
        );
        let guard = acquire_lock(&locks, "p-reindex", "reindex").unwrap();
        drop(guard);
    }

    #[test]
    fn db_holders_announce_live_release_and_stale_reap() {
        let tmp = TempDir::new("db-holders");
        let db = tmp.path().join("index").join("app-abc.db");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let root_a = tmp.path().join("a");
        let root_b = tmp.path().join("b");
        fs::create_dir_all(&root_a).unwrap();
        fs::create_dir_all(&root_b).unwrap();

        let guard = announce_db_holder(&db, root_a.to_string_lossy().as_ref()).unwrap();
        assert!(guard.file_path().is_file());
        assert!(has_live_holder(&db, None));
        // Excluding the announcing root reports no other holders.
        assert!(!has_live_holder(
            &db,
            Some(root_a.to_string_lossy().as_ref())
        ));
        let live = live_holder_roots(&db, None).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(
            live[0],
            normalize_abs(&root_a).to_string_lossy().into_owned()
        );

        drop(guard);
        assert!(!has_live_holder(&db, None));

        // A dead-pid marker is reaped opportunistically.
        let stale_path = holders_dir(&db).join("dead.json");
        let stale = HolderFile {
            pid: 2_000_000_000,
            root: normalize_abs(&root_b).to_string_lossy().into_owned(),
            started_at: iso8601_now(),
        };
        fs::write(&stale_path, serde_json::to_string(&stale).unwrap()).unwrap();
        assert!(!has_live_holder(&db, None));
        assert!(!stale_path.exists());
        remove_holders_dir(&db);
        assert!(!holders_dir(&db).exists());
    }

    #[test]
    fn db_family_unlink_counts_bytes_and_removes_holders() {
        let tmp = TempDir::new("db-family");
        let db = tmp.path().join("app.db");
        fs::write(&db, b"base").unwrap();
        fs::write(tmp.path().join("app.db-wal"), b"wal-data").unwrap();
        fs::write(tmp.path().join("app.db-shm"), b"shm").unwrap();
        let guard = announce_db_holder(&db, tmp.path().to_string_lossy().as_ref()).unwrap();
        assert!(holders_dir(&db).is_dir());

        let mut deleted = Vec::new();
        let mut bytes = 0;
        for path in db_family_paths(&db) {
            let outcome = try_unlink(&path);
            if outcome.deleted {
                deleted.push(path);
                bytes += outcome.bytes;
            }
            assert!(outcome.error.is_none(), "{:?}", outcome.error);
        }
        drop(guard);
        remove_holders_dir(&db);
        assert_eq!(deleted.len(), 3);
        assert!(bytes >= 10);
        assert!(!db.exists());
        assert!(!holders_dir(&db).exists());
    }

    #[test]
    fn daemon_pid_file_written_and_removed() {
        let tmp = TempDir::new("daemon-pid");
        let guard = write_daemon_pid_file(tmp.path()).unwrap();
        let raw = fs::read_to_string(guard.path()).unwrap();
        let first: u32 = raw.lines().next().unwrap().parse().unwrap();
        assert_eq!(first, std::process::id());
        let path = guard.path().to_path_buf();
        drop(guard);
        assert!(!path.exists());
    }
}
